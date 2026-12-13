<template>
  <div
    class="playlist-rack-wrap"
    :class="{ 'playlist-rack-wrap--dragging': dragState.active }"
  >
    <ul
      ref="rackList"
      class="playlist-rack"
      :class="{
        'playlist-rack--compact': compact,
        'playlist-rack--sortable': canDrag,
      }"
      @click.capture="onRackClickCapture"
      @dragstart.prevent
    >
      <li
        v-for="(item, idx) in displayItems"
        :key="item.id"
        :data-id="item.id"
        class="tape-card"
        :class="{
          'tape-card--pinned': item.pinned,
          'tape-card--expanded': expandedId === item.id,
          'tape-card--editing':
            renamingId === item.id || editingTagsId === item.id,
          'tape-card--sortable': canDrag,
          'tape-card--placeholder':
            dragState.active && dragState.id === item.id,
        }"
        @mouseenter="onCardEnter(item)"
        @mouseleave="onCardLeave(item)"
        @contextmenu.prevent="openMenu($event, item)"
      >
        <div
          class="tape-main-row"
          @pointerdown="onRowPointerDown($event, item)"
        >
          <!-- Fixed index / pin indicator / hover grip handle -->
          <span
            v-if="showIndex"
            class="tape-slot mono-stamp"
            :class="{
              'tape-slot--pinned': item.pinned,
              'tape-slot--draggable': canDrag,
            }"
            :title="
              canDrag
                ? $t('library.dragToReorder') || '拖拽调整固定顺序'
                : item.pinned
                ? $t('library.pinned') || '已置顶'
                : ''
            "
          >
            <span v-if="item.pinned" class="pin-dot" aria-hidden="true"></span>
            <span class="slot-glyph">
              <span class="slot-num">{{ pad(idx + 1) }}</span>
              <svg-icon
                v-if="canDrag"
                icon-class="grip"
                class="slot-grip"
                aria-hidden="true"
              />
            </span>
          </span>
          <span
            v-else-if="canDrag"
            class="tape-slot tape-slot--compact-grip tape-slot--draggable"
            :class="{ 'tape-slot--pinned': item.pinned }"
            :title="$t('library.dragToReorder') || '拖拽调整固定顺序'"
          >
            <span v-if="item.pinned" class="pin-dot" aria-hidden="true"></span>
            <svg-icon icon-class="grip" class="slot-grip-always" aria-hidden="true" />
          </span>

          <!-- 2x2 Mosaic / Single Cover Frame (Cover-Stays-In-The-Frame) -->
          <div class="tape-cover-wrap">
            <div
              class="tape-cover"
              :class="{
                'tape-cover--mosaic': getCovers(item).length === 4,
                'tape-cover--empty': getCovers(item).length === 0,
              }"
            >
              <template v-if="getCovers(item).length > 0">
                <img
                  v-for="(src, cIdx) in getCovers(item)"
                  :key="`${item.id}-${cIdx}-${src}`"
                  :src="src"
                  :alt="cIdx === 0 ? item.name : ''"
                  class="tape-cover-img"
                  loading="lazy"
                  @error="markCoverFailed(src)"
                />
              </template>
              <div v-else class="tape-cover-blank" aria-hidden="true">
                <span class="reel"></span>
                <span class="reel"></span>
              </div>
            </div>

            <button
              type="button"
              class="tape-play-overlay"
              :title="$t('common.play')"
              :aria-label="`${$t('common.play')} ${item.name}`"
              @click.stop="play(item, false)"
            >
              <span class="tape-play-btn">
                <svg-icon icon-class="play" />
              </span>
            </button>
          </div>

          <!-- Primary Name / Subtitle / Representative Artists -->
          <div class="tape-body">
            <div class="tape-title-line">
              <input
                v-if="renamingId === item.id"
                ref="renameInput"
                v-model="renamingTitle"
                type="text"
                class="tape-rename-input"
                maxlength="80"
                @click.stop
                @keydown.enter.prevent="confirmRename(item)"
                @keydown.esc.prevent="cancelRename"
                @blur="confirmRename(item)"
              />
              <router-link
                v-else
                class="tape-title"
                :to="{ name: 'playlist', params: { id: String(item.id) } }"
              >
                {{ splitTitle(item.name).primary }}
              </router-link>

              <div
                v-if="renamingId !== item.id && getTags(item).length > 0"
                class="tape-tags"
              >
                <button
                  v-for="tag in getTags(item).slice(0, 2)"
                  :key="tag"
                  type="button"
                  class="tape-tag mono-stamp"
                  :title="`${$t('library.filterByTag') || '按场景筛选'}: ${tag}`"
                  @click.stop="$emit('filter-tag', tag)"
                >
                  {{ tag }}
                </button>
              </div>
            </div>

            <!-- Subtitle or short description -->
            <div v-if="subtitleLine(item)" class="tape-subtitle">
              {{ subtitleLine(item) }}
            </div>

            <!-- Representative artists or search match snippet -->
            <div v-if="matchHint(item)" class="tape-match">
              <span class="match-label mono-stamp">MATCH</span>
              <span class="match-text">{{ matchHint(item) }}</span>
            </div>
            <div v-else-if="artistsLine(item)" class="tape-artists">
              {{ artistsLine(item) }}
            </div>
          </div>

          <!-- Right slot: Track count + duration / quick actions on hover -->
          <div class="tape-end">
            <div class="tape-stats mono-stamp">
              <span class="stat-tracks">{{ item.trackCount || 0 }} TRK</span>
              <span v-if="formatMins(item.totalDurationMs)" class="stat-dur">
                {{ formatMins(item.totalDurationMs) }}
              </span>
            </div>

            <div class="tape-actions">
              <button
                type="button"
                class="tape-icon-btn"
                :class="{ active: expandedId === item.id }"
                :title="$t('library.linerNotes') || '速览曲目与简介'"
                :aria-label="$t('library.linerNotes') || '速览曲目与简介'"
                @click.stop="toggleExpand(item)"
              >
                <svg-icon icon-class="list" />
              </button>
              <button
                type="button"
                class="tape-icon-btn"
                :class="{ active: item.pinned }"
                :title="
                  item.pinned
                    ? $t('library.unpinPlaylist') || '取消置顶'
                    : $t('library.pinPlaylist') || '置顶歌单'
                "
                :aria-label="
                  item.pinned
                    ? $t('library.unpinPlaylist') || '取消置顶'
                    : $t('library.pinPlaylist') || '置顶歌单'
                "
                @click.stop="togglePin(item)"
              >
                <svg-icon :icon-class="item.pinned ? 'pin-filled' : 'pin'" />
              </button>
            </div>
          </div>
        </div>

        <!-- Hover quick-peek liner notes (non-intrusive, appears after short dwell) -->
        <div
          v-if="
            !dragState.active &&
            hoverPeekId === item.id &&
            expandedId !== item.id &&
            editingTagsId !== item.id &&
            renamingId !== item.id &&
            hasPeekContent(item)
          "
          class="tape-hover-peek"
          role="tooltip"
        >
          <p v-if="item.description" class="peek-desc">
            {{ item.description }}
          </p>
          <ul
            v-if="item.previewTracks && item.previewTracks.length > 0"
            class="peek-tracks"
          >
            <li
              v-for="(trk, tIdx) in item.previewTracks.slice(0, 4)"
              :key="`${item.id}-peek-${trk.id}`"
              class="peek-track"
            >
              <span class="peek-idx mono-stamp">{{ pad2(tIdx + 1) }}</span>
              <span class="peek-name">{{ trk.name }}</span>
              <span v-if="trk.artist" class="peek-artist">{{ trk.artist }}</span>
            </li>
          </ul>
        </div>

        <!-- Expanded inline Liner Notes drawer (click list icon) -->
        <div
          v-if="expandedId === item.id"
          class="tape-drawer"
          @click.stop
        >
          <p v-if="item.description" class="drawer-desc">
            {{ item.description }}
          </p>

          <ul
            v-if="item.previewTracks && item.previewTracks.length > 0"
            class="drawer-tracks"
          >
            <li
              v-for="(trk, tIdx) in item.previewTracks"
              :key="`${item.id}-trk-${trk.id}`"
              class="drawer-track"
              @click="playTrackFromPlaylist(item, trk.id)"
            >
              <span class="drawer-track-idx mono-stamp">{{ pad2(tIdx + 1) }}</span>
              <span class="drawer-track-name">{{ trk.name }}</span>
              <span v-if="trk.artist" class="drawer-track-artist">{{
                trk.artist
              }}</span>
            </li>
          </ul>

          <div class="drawer-foot">
            <div class="drawer-foot-left">
              <button
                type="button"
                class="drawer-mini-btn mono-stamp"
                @click="play(item, true)"
              >
                <svg-icon icon-class="shuffle" />
                <span>{{ $t('player.shuffle') }}</span>
              </button>
              <button
                type="button"
                class="drawer-mini-btn mono-stamp"
                @click="openTagEditor(item)"
              >
                <span>{{ $t('library.editTags') || 'TAGS' }}</span>
              </button>
            </div>
            <router-link
              class="drawer-open-link mono-stamp"
              :to="{ name: 'playlist', params: { id: String(item.id) } }"
            >
              {{ $t('library.openTape') || 'OPEN' }} →
            </router-link>
          </div>
        </div>

        <!-- Inline scene tag editor -->
        <div
          v-if="editingTagsId === item.id"
          class="tape-tag-editor"
          @click.stop
        >
          <div class="tag-editor-head">
            <span class="mono-stamp tag-editor-label">{{
              $t('library.sceneTags') || 'SCENE TAGS'
            }}</span>
            <button
              type="button"
              class="tag-editor-reset mono-stamp"
              @click="resetAutoTags(item)"
            >
              AUTO
            </button>
          </div>

          <div class="tag-presets">
            <button
              v-for="preset in presetTags"
              :key="preset"
              type="button"
              class="tag-preset-btn mono-stamp"
              :class="{ on: editingTagsDraft.includes(preset) }"
              @click="toggleDraftTag(preset)"
            >
              {{ preset }}
            </button>
          </div>

          <div class="tag-editor-row">
            <input
              ref="tagInput"
              v-model="customTagInput"
              type="text"
              class="tag-custom-input"
              :placeholder="
                $t('library.customTagPlaceholder') ||
                '自定义标签，逗号分隔 (如 DRIVE, WORKOUT)'
              "
              @keydown.enter.prevent="saveTags(item)"
              @keydown.esc.prevent="cancelTagEditor"
            />
            <button
              type="button"
              class="tag-save-btn mono-stamp"
              @click="saveTags(item)"
            >
              SAVE
            </button>
            <button
              type="button"
              class="tag-cancel-btn mono-stamp"
              @click="cancelTagEditor"
            >
              ✕
            </button>
          </div>
        </div>
      </li>
    </ul>

    <!-- Floating drag ghost card -->
    <div
      v-if="dragState.active && draggingItem"
      class="tape-drag-ghost"
      :class="{
        'tape-drag-ghost--pinned': dragState.previewPinned,
      }"
      :style="ghostStyle"
      aria-hidden="true"
    >
      <span
        class="tape-slot mono-stamp"
        :class="{ 'tape-slot--pinned': dragState.previewPinned }"
      >
        <span
          v-if="dragState.previewPinned"
          class="pin-dot"
          aria-hidden="true"
        ></span>
        <svg-icon icon-class="grip" class="ghost-grip" />
      </span>

      <div class="tape-cover-wrap tape-cover-wrap--ghost">
        <div
          class="tape-cover"
          :class="{
            'tape-cover--mosaic': getCovers(draggingItem).length === 4,
            'tape-cover--empty': getCovers(draggingItem).length === 0,
          }"
        >
          <template v-if="getCovers(draggingItem).length > 0">
            <img
              v-for="(src, cIdx) in getCovers(draggingItem)"
              :key="`ghost-${draggingItem.id}-${cIdx}-${src}`"
              :src="src"
              alt=""
              class="tape-cover-img"
            />
          </template>
          <div v-else class="tape-cover-blank">
            <span class="reel"></span>
            <span class="reel"></span>
          </div>
        </div>
      </div>

      <div class="tape-body">
        <div class="tape-title-line">
          <span class="tape-title tape-title--ghost">
            {{ splitTitle(draggingItem.name).primary }}
          </span>
        </div>
        <div v-if="subtitleLine(draggingItem)" class="tape-subtitle">
          {{ subtitleLine(draggingItem) }}
        </div>
      </div>

      <div class="ghost-status mono-stamp">
        <span
          v-if="dragState.previewPinned !== dragState.originPinned"
          class="ghost-pin-badge"
          :class="{
            'ghost-pin-badge--on': dragState.previewPinned,
            'ghost-pin-badge--off': !dragState.previewPinned,
          }"
        >
          <svg-icon
            :icon-class="dragState.previewPinned ? 'pin-filled' : 'pin'"
          />
          <span>{{ dragState.previewPinned ? 'PIN' : 'UNPIN' }}</span>
        </span>
        <span v-else class="ghost-slot-idx">
          {{ pad(draggingIndex + 1) }}
        </span>
      </div>
    </div>

    <ContextMenu ref="menu">
      <div class="item" @click="play(rightClickedItem, false)">
        {{ $t('common.play') }}
      </div>
      <div class="item" @click="play(rightClickedItem, true)">
        {{ $t('player.shuffle') }}
      </div>
      <div class="item" @click="togglePin(rightClickedItem)">
        {{
          rightClickedItem?.pinned
            ? $t('library.unpinPlaylist') || '取消置顶'
            : $t('library.pinPlaylist') || '置顶歌单'
        }}
      </div>
      <div class="item" @click="openTagEditor(rightClickedItem)">
        {{ $t('library.editSceneTags') || '编辑场景标签' }}
      </div>
      <div class="item" @click="startRename(rightClickedItem)">
        {{ $t('contextMenu.renamePlaylist') || '重命名歌单' }}
      </div>
      <div class="item" @click="deletePlaylistItem(rightClickedItem)">
        {{ $t('contextMenu.deletePlaylist') || '删除歌单' }}
      </div>
    </ContextMenu>
  </div>
</template>

<script>
import { mapActions } from 'vuex';
import ContextMenu from '@/components/ContextMenu.vue';
import SvgIcon from '@/components/SvgIcon.vue';
import {
  updatePlaylistMeta,
  deletePlaylist,
} from '@/api/playlist';
import { resizeImage } from '@/utils/filters';

const PRESET_TAGS = ['FOCUS', 'GROOVE', 'NIGHT', 'SLEEP', 'CHILL', 'WORKOUT'];

export default {
  name: 'PlaylistRack',
  components: {
    ContextMenu,
    SvgIcon,
  },
  props: {
    items: { type: Array, required: true },
    searchQuery: { type: String, default: '' },
    showIndex: { type: Boolean, default: true },
    compact: { type: Boolean, default: false },
    sortable: { type: Boolean, default: false },
  },
  emits: ['filter-tag', 'reorder'],
  data() {
    return {
      presetTags: PRESET_TAGS,
      failedCoverUrls: {},
      rightClickedItem: null,
      renamingId: null,
      renamingTitle: '',
      expandedId: null,
      editingTagsId: null,
      editingTagsDraft: [],
      customTagInput: '',
      hoverPeekId: null,
      hoverTimer: null,
      dragPreviewItems: null,
      suppressNextClick: false,
      suppressClickTimer: null,
      dragState: {
        pending: false,
        active: false,
        id: null,
        pointerId: null,
        startX: 0,
        startY: 0,
        offsetX: 0,
        offsetY: 0,
        ghostX: 0,
        ghostY: 0,
        width: 0,
        threshold: 6,
        originPinned: false,
        previewPinned: false,
        otherPinnedCount: 0,
        originIds: [],
        lastSwapId: null,
        lastSwapAt: 0,
      },
    };
  },
  computed: {
    canDrag() {
      return (
        this.sortable &&
        this.items.length > 1 &&
        this.renamingId === null &&
        this.editingTagsId === null
      );
    },
    displayItems() {
      if (this.dragState.active && Array.isArray(this.dragPreviewItems)) {
        return this.dragPreviewItems;
      }
      return this.items;
    },
    draggingIndex() {
      if (!this.dragState.active) return -1;
      return this.displayItems.findIndex(it => it.id === this.dragState.id);
    },
    draggingItem() {
      if (this.draggingIndex === -1) return null;
      return this.displayItems[this.draggingIndex];
    },
    ghostStyle() {
      return {
        width: `${this.dragState.width}px`,
        transform: `translate3d(${Math.round(this.dragState.ghostX)}px, ${Math.round(
          this.dragState.ghostY
        )}px, 0)`,
      };
    },
    padWidth() {
      return Math.max(2, String(this.displayItems.length).length);
    },
  },
  beforeUnmount() {
    this.clearHoverTimer();
    this.cleanupDragListeners();
    if (this.suppressClickTimer) {
      clearTimeout(this.suppressClickTimer);
      this.suppressClickTimer = null;
    }
  },
  methods: {
    ...mapActions(['showToast']),
    pad(n) {
      return String(n).padStart(this.padWidth, '0');
    },
    pad2(n) {
      return String(n).padStart(2, '0');
    },
    formatMins(ms) {
      if (!ms || ms < 60_000) return '';
      const mins = Math.round(ms / 60_000);
      return `${mins} MIN`;
    },
    splitTitle(raw) {
      const name = String(raw || '').trim();
      if (!name) return { primary: '', subtitle: '' };
      const separators = [' · ', ' — ', ' – ', ' | ', ' - ', '｜'];
      for (const sep of separators) {
        const idx = name.indexOf(sep);
        if (idx > 0 && idx < name.length - sep.length) {
          return {
            primary: name.slice(0, idx).trim(),
            subtitle: name.slice(idx + sep.length).trim(),
          };
        }
      }
      return { primary: name, subtitle: '' };
    },
    getTags(item) {
      if (!item) return [];
      if (item.tagsCustom) {
        return Array.isArray(item.tags) ? item.tags : [];
      }
      if (Array.isArray(item.tags) && item.tags.length > 0) {
        return item.tags;
      }
      return Array.isArray(item.inferredTags) ? item.inferredTags : [];
    },
    subtitleLine(item) {
      const { subtitle } = this.splitTitle(item?.name);
      if (subtitle) return subtitle;
      const desc = (item?.description || '').trim();
      return desc || '';
    },
    artistsLine(item) {
      const artists = item?.previewArtists;
      if (Array.isArray(artists) && artists.length > 0) {
        return artists.slice(0, 4).join(' · ');
      }
      const tracks = item?.previewTracks;
      if (Array.isArray(tracks) && tracks.length > 0) {
        return tracks
          .slice(0, 3)
          .map(t => t.name)
          .filter(Boolean)
          .join(' · ');
      }
      return '';
    },
    matchHint(item) {
      const kw = (this.searchQuery || '').trim().toLowerCase();
      if (!kw || !item) return '';
      const { primary, subtitle } = this.splitTitle(item.name);
      if (
        primary.toLowerCase().includes(kw) ||
        subtitle.toLowerCase().includes(kw)
      ) {
        return '';
      }
      const artists = Array.isArray(item.previewArtists)
        ? item.previewArtists
        : [];
      const matchedArtist = artists.find(a => a.toLowerCase().includes(kw));
      if (matchedArtist) return matchedArtist;

      const tracks = Array.isArray(item.previewTracks)
        ? item.previewTracks
        : [];
      const matchedTrack = tracks.find(
        t =>
          (t.name && t.name.toLowerCase().includes(kw)) ||
          (t.artist && t.artist.toLowerCase().includes(kw))
      );
      if (matchedTrack) {
        return matchedTrack.artist
          ? `${matchedTrack.name} — ${matchedTrack.artist}`
          : matchedTrack.name;
      }

      const desc = (item.description || '').trim();
      if (desc && desc.toLowerCase().includes(kw)) {
        const idx = desc.toLowerCase().indexOf(kw);
        const start = Math.max(0, idx - 12);
        const snippet = desc.slice(start, start + 52).trim();
        return start > 0 ? `…${snippet}` : snippet;
      }

      const indexStr = (item.searchIndex || '').trim();
      if (indexStr) {
        const parts = indexStr.split(' · ');
        const hit = parts.find(p => p.includes(kw));
        if (hit) return hit;
      }
      return '';
    },
    getCovers(item) {
      const isValidRaw = url => {
        if (!url || typeof url !== 'string') return false;
        const t = url.trim();
        return (
          Boolean(t) &&
          !t.endsWith('/img/cover-blank.svg') &&
          !t.includes('126.net')
        );
      };

      const rawList = [];
      if (Array.isArray(item?.previewCovers) && item.previewCovers.length > 0) {
        rawList.push(...item.previewCovers);
      } else if (isValidRaw(item?.coverImgUrl)) {
        rawList.push(item.coverImgUrl);
      }

      const resolved = [];
      const seen = new Set();
      for (const raw of rawList) {
        if (!isValidRaw(raw)) continue;
        const url = resizeImage(raw, 256);
        if (
          !url ||
          url.endsWith('/img/cover-blank.svg') ||
          this.failedCoverUrls[url] ||
          seen.has(url)
        ) {
          continue;
        }
        seen.add(url);
        resolved.push(url);
        if (resolved.length === 4) break;
      }

      if (resolved.length >= 4) return resolved.slice(0, 4);
      if (resolved.length >= 1) return [resolved[0]];
      return [];
    },
    markCoverFailed(url) {
      if (!url) return;
      this.failedCoverUrls = { ...this.failedCoverUrls, [url]: true };
    },
    hasPeekContent(item) {
      return Boolean(
        (item?.description && item.description.trim()) ||
          (item?.previewTracks && item.previewTracks.length > 0)
      );
    },
    clearHoverTimer() {
      if (this.hoverTimer) {
        clearTimeout(this.hoverTimer);
        this.hoverTimer = null;
      }
    },
    onCardEnter(item) {
      this.clearHoverTimer();
      if (this.dragState.active || this.dragState.pending) return;
      if (!item || !this.hasPeekContent(item)) return;
      this.hoverTimer = setTimeout(() => {
        if (!this.dragState.active) {
          this.hoverPeekId = item.id;
        }
      }, 560);
    },
    onCardLeave(item) {
      this.clearHoverTimer();
      if (item && this.hoverPeekId === item.id) {
        this.hoverPeekId = null;
      }
    },
    onRackClickCapture(e) {
      if (this.suppressNextClick) {
        e.preventDefault();
        e.stopPropagation();
        this.suppressNextClick = false;
        if (this.suppressClickTimer) {
          clearTimeout(this.suppressClickTimer);
          this.suppressClickTimer = null;
        }
      }
    },
    onRowPointerDown(e, item) {
      if (!this.canDrag || !item) return;
      if (e.pointerType === 'mouse' && e.button !== 0) return;
      const target = e.target;
      if (
        target?.closest(
          'button, input, textarea, .tape-play-overlay, .tape-actions, .tape-tags'
        )
      ) {
        return;
      }

      const fromHandle = Boolean(target?.closest('.tape-slot'));
      const cardEl = e.currentTarget?.closest('.tape-card');
      if (!cardEl) return;
      const rect = cardEl.getBoundingClientRect();

      if (fromHandle) {
        e.preventDefault();
      }

      this.dragState = {
        pending: true,
        active: false,
        id: item.id,
        pointerId: e.pointerId,
        startX: e.clientX,
        startY: e.clientY,
        offsetX: e.clientX - rect.left,
        offsetY: e.clientY - rect.top,
        ghostX: rect.left,
        ghostY: rect.top,
        width: rect.width,
        threshold: fromHandle ? 3 : 6,
        originPinned: Boolean(item.pinned),
        previewPinned: Boolean(item.pinned),
        otherPinnedCount: this.items.filter(
          it => it.id !== item.id && Boolean(it.pinned)
        ).length,
        originIds: this.items.map(it => it.id),
        lastSwapId: null,
        lastSwapAt: 0,
      };

      window.addEventListener('pointermove', this.onWindowPointerMove, {
        passive: false,
      });
      window.addEventListener('pointerup', this.onWindowPointerUp);
      window.addEventListener('pointercancel', this.onWindowPointerCancel);
      window.addEventListener('keydown', this.onDragKeydown);
    },
    onWindowPointerMove(e) {
      if (!this.dragState.pending && !this.dragState.active) return;
      if (
        this.dragState.pointerId !== null &&
        e.pointerId !== this.dragState.pointerId
      ) {
        return;
      }

      const dx = e.clientX - this.dragState.startX;
      const dy = e.clientY - this.dragState.startY;

      if (!this.dragState.active) {
        if (Math.hypot(dx, dy) < this.dragState.threshold) return;
        this.activateDrag();
      }

      e.preventDefault();
      this.dragState.ghostX = e.clientX - this.dragState.offsetX;
      this.dragState.ghostY = e.clientY - this.dragState.offsetY;

      this.maybeAutoScroll(e.clientY);
      this.updateDragTarget(e.clientX, e.clientY);
    },
    activateDrag() {
      this.clearHoverTimer();
      this.hoverPeekId = null;
      this.expandedId = null;
      this.dragState.active = true;
      this.dragPreviewItems = this.items.map(it => ({ ...it }));
      document.body.style.userSelect = 'none';
      document.body.style.cursor = 'grabbing';
    },
    maybeAutoScroll(clientY) {
      const scroller = this.$el?.closest('main');
      if (!scroller) return;
      const rect = scroller.getBoundingClientRect();
      const edge = 64;
      if (clientY < rect.top + edge) {
        scroller.scrollTop -= Math.max(4, Math.round((rect.top + edge - clientY) * 0.28));
      } else if (clientY > rect.bottom - edge) {
        scroller.scrollTop += Math.max(4, Math.round((clientY - (rect.bottom - edge)) * 0.28));
      }
    },
    computePreviewPinned(toIdx) {
      const { otherPinnedCount, originPinned } = this.dragState;
      if (toIdx < otherPinnedCount) return true;
      if (toIdx > otherPinnedCount) return false;
      return originPinned;
    },
    updateDragTarget(clientX, clientY) {
      const listEl = this.$refs.rackList;
      if (!listEl || !Array.isArray(this.dragPreviewItems)) return;
      const cardEls = listEl.querySelectorAll('.tape-card[data-id]');
      let hitId = null;
      let nearestId = null;
      let nearestDist = Infinity;

      for (const el of cardEls) {
        const rawId = el.getAttribute('data-id');
        if (!rawId) continue;
        const r = el.getBoundingClientRect();
        if (
          clientX >= r.left &&
          clientX <= r.right &&
          clientY >= r.top &&
          clientY <= r.bottom
        ) {
          hitId = rawId;
          break;
        }
        const cx = Math.max(r.left, Math.min(clientX, r.right));
        const cy = Math.max(r.top, Math.min(clientY, r.bottom));
        const dist = Math.hypot(clientX - cx, clientY - cy);
        if (dist < nearestDist && dist <= 36) {
          nearestDist = dist;
          nearestId = rawId;
        }
      }

      const targetRawId = hitId || nearestId;
      if (!targetRawId || String(this.dragState.id) === targetRawId) return;

      const now = Date.now();
      if (
        this.dragState.lastSwapId === targetRawId &&
        now - this.dragState.lastSwapAt < 130
      ) {
        return;
      }

      const fromIdx = this.dragPreviewItems.findIndex(
        it => String(it.id) === String(this.dragState.id)
      );
      const toIdx = this.dragPreviewItems.findIndex(
        it => String(it.id) === targetRawId
      );
      if (fromIdx === -1 || toIdx === -1 || fromIdx === toIdx) return;

      const nextList = [...this.dragPreviewItems];
      const [moved] = nextList.splice(fromIdx, 1);
      const nextPinned = this.computePreviewPinned(toIdx);
      moved.pinned = nextPinned;
      nextList.splice(toIdx, 0, moved);

      this.dragPreviewItems = nextList;
      this.dragState.previewPinned = nextPinned;
      this.dragState.lastSwapId = targetRawId;
      this.dragState.lastSwapAt = now;
    },
    onWindowPointerUp(e) {
      if (
        this.dragState.pointerId !== null &&
        e.pointerId !== this.dragState.pointerId
      ) {
        return;
      }
      this.finishDrag(false);
    },
    onWindowPointerCancel() {
      this.finishDrag(true);
    },
    onDragKeydown(e) {
      if (e.key === 'Escape' && (this.dragState.active || this.dragState.pending)) {
        e.preventDefault();
        this.finishDrag(true);
      }
    },
    cleanupDragListeners() {
      window.removeEventListener('pointermove', this.onWindowPointerMove);
      window.removeEventListener('pointerup', this.onWindowPointerUp);
      window.removeEventListener('pointercancel', this.onWindowPointerCancel);
      window.removeEventListener('keydown', this.onDragKeydown);
      document.body.style.userSelect = '';
      document.body.style.cursor = '';
    },
    finishDrag(cancelled) {
      const wasActive = this.dragState.active;
      const preview = this.dragPreviewItems;
      const originIds = this.dragState.originIds;
      const originPinned = this.dragState.originPinned;
      const draggedId = this.dragState.id;

      this.cleanupDragListeners();
      this.dragState.pending = false;
      this.dragState.active = false;
      this.dragState.id = null;
      this.dragState.pointerId = null;
      this.dragPreviewItems = null;

      if (!wasActive) return;

      this.suppressNextClick = true;
      if (this.suppressClickTimer) clearTimeout(this.suppressClickTimer);
      this.suppressClickTimer = setTimeout(() => {
        this.suppressNextClick = false;
        this.suppressClickTimer = null;
      }, 100);

      if (cancelled || !Array.isArray(preview) || preview.length === 0) return;

      const draggedEntry = preview.find(it => it.id === draggedId);
      const finalPinned = draggedEntry ? Boolean(draggedEntry.pinned) : originPinned;
      const pinChanged = finalPinned !== originPinned;
      const orderChanged =
        preview.length === originIds.length &&
        preview.some((it, i) => it.id !== originIds[i]);

      if (!orderChanged && !pinChanged) return;

      this.$emit('reorder', {
        items: preview.map(it => ({
          id: it.id,
          pinned: Boolean(it.pinned),
        })),
        draggedId,
        pinChanged,
        nextPinned: finalPinned,
      });
    },
    toggleExpand(item) {
      if (!item) return;
      this.clearHoverTimer();
      this.hoverPeekId = null;
      this.expandedId = this.expandedId === item.id ? null : item.id;
    },
    play(item, shuffle = false) {
      if (!item) return;
      const player = this.$store.state.player;
      if (shuffle && !player.shuffle) {
        player.shuffle = true;
      }
      player.playPlaylistByID(item.id, 'first', true);
    },
    playTrackFromPlaylist(item, trackId) {
      if (!item) return;
      const player = this.$store.state.player;
      player.playPlaylistByID(item.id, trackId, false);
    },
    openMenu(e, item) {
      this.clearHoverTimer();
      this.hoverPeekId = null;
      this.rightClickedItem = item;
      this.$refs.menu?.openMenu(e);
    },
    togglePin(item) {
      if (!item) return;
      const nextPinned = !item.pinned;
      updatePlaylistMeta({ id: item.id, pinned: nextPinned })
        .then(res => {
          if (res.code === 200 || res.ok) {
            this.$store.dispatch('fetchLikedPlaylist');
            this.showToast(
              nextPinned
                ? this.$t('toast.pinned') || '已置顶歌单'
                : this.$t('toast.unpinned') || '已取消置顶'
            );
          }
        })
        .catch(() => {
          this.showToast('Failed to update pin');
        });
    },
    openTagEditor(item) {
      if (!item) return;
      this.clearHoverTimer();
      this.hoverPeekId = null;
      this.expandedId = null;
      this.editingTagsId = item.id;
      const current = this.getTags(item);
      this.editingTagsDraft = current.filter(t => this.presetTags.includes(t));
      const extras = current.filter(t => !this.presetTags.includes(t));
      this.customTagInput = extras.join(', ');
      this.$nextTick(() => {
        const input = Array.isArray(this.$refs.tagInput)
          ? this.$refs.tagInput[0]
          : this.$refs.tagInput;
        input?.focus();
      });
    },
    toggleDraftTag(tag) {
      if (this.editingTagsDraft.includes(tag)) {
        this.editingTagsDraft = this.editingTagsDraft.filter(t => t !== tag);
      } else {
        this.editingTagsDraft = [...this.editingTagsDraft, tag];
      }
    },
    cancelTagEditor() {
      this.editingTagsId = null;
      this.editingTagsDraft = [];
      this.customTagInput = '';
    },
    saveTags(item) {
      if (!item) return;
      const customParts = (this.customTagInput || '')
        .split(/[,，、/;]+/)
        .map(s => s.trim().replace(/^#/, '').toUpperCase())
        .filter(Boolean);
      const merged = Array.from(
        new Set([...this.editingTagsDraft, ...customParts])
      );
      const payload = merged.length > 0 ? merged.join(',') : '-';
      this.cancelTagEditor();
      updatePlaylistMeta({ id: item.id, tags: payload })
        .then(res => {
          if (res.code === 200 || res.ok) {
            this.$store.dispatch('fetchLikedPlaylist');
            this.showToast(this.$t('toast.tagsUpdated') || '已更新场景标签');
          }
        })
        .catch(() => {
          this.showToast('Failed to save tags');
        });
    },
    resetAutoTags(item) {
      if (!item) return;
      this.cancelTagEditor();
      // Empty string restores automatic inference
      updatePlaylistMeta({ id: item.id, tags: '' })
        .then(res => {
          if (res.code === 200 || res.ok) {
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
    startRename(item) {
      if (!item) return;
      this.clearHoverTimer();
      this.hoverPeekId = null;
      this.renamingId = item.id;
      this.renamingTitle = item.name || '';
      this.$nextTick(() => {
        const input = Array.isArray(this.$refs.renameInput)
          ? this.$refs.renameInput[0]
          : this.$refs.renameInput;
        input?.focus();
        input?.select();
      });
    },
    cancelRename() {
      this.renamingId = null;
      this.renamingTitle = '';
    },
    confirmRename(item) {
      if (!item || this.renamingId !== item.id) return;
      const trimmed = (this.renamingTitle || '').trim();
      this.renamingId = null;
      if (!trimmed || trimmed === item.name) return;
      updatePlaylistMeta({ id: item.id, name: trimmed })
        .then(res => {
          if (res.code === 200 || res.ok) {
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
    deletePlaylistItem(item) {
      if (!item) return;
      if (confirm(`确定要删除歌单「${item.name}」？`)) {
        deletePlaylist(item.id).then(res => {
          if (res.code === 200 || res.ok) {
            this.$store.dispatch('fetchLikedPlaylist');
            this.showToast(this.$t('toast.deleted') || '已删除歌单');
          } else {
            this.showToast('Failed to delete');
          }
        });
      }
    },
  },
};
</script>

<style lang="scss" scoped>
.playlist-rack {
  list-style: none;
  margin: 0;
  padding: 0;
  display: grid;
  grid-template-columns: repeat(2, minmax(0, 1fr));
  gap: 8px 14px;
}

@media (max-width: 960px) {
  .playlist-rack {
    grid-template-columns: minmax(0, 1fr);
    gap: 6px;
  }
}

.tape-card {
  position: relative;
  min-width: 0;
  border-radius: 8px;
  border: 1px solid transparent;
  background: transparent;
  transition: background-color var(--motion-fast) var(--ease-out),
    border-color var(--motion-fast) var(--ease-out);

  &:hover,
  &:focus-within {
    background: var(--housing-elev);
    border-color: var(--housing-hairline);
  }

  &--expanded,
  &--editing {
    background: var(--housing-elev);
    border-color: var(--housing-divider);
  }

  &--placeholder {
    background: var(--housing-elev);
    border: 1px dashed var(--tape-orange);
    opacity: 0.36;
    pointer-events: none;

    .tape-play-overlay,
    .tape-actions {
      opacity: 0 !important;
    }
  }
}

.playlist-rack-wrap--dragging .tape-card:not(.tape-card--placeholder):hover {
  background: transparent;
  border-color: transparent;
}

.tape-main-row {
  position: relative;
  display: flex;
  align-items: center;
  gap: 13px;
  padding: 9px 12px 9px 10px;
  min-width: 0;
}

/* Slot number, pin indicator & hover grip handle */
.tape-slot {
  position: relative;
  flex: none;
  display: inline-flex;
  flex-direction: column;
  align-items: center;
  justify-content: center;
  gap: 4px;
  min-width: 22px;
  min-height: 24px;
  font-size: 11px;
  color: var(--ink-soft);
  opacity: 0.72;
  letter-spacing: 0.08em;
  font-variant-numeric: tabular-nums;
  transition: color var(--motion-fast) var(--ease-out),
    opacity var(--motion-fast) var(--ease-out);

  &--pinned {
    color: var(--ink-mid);
    opacity: 1;
  }

  &--draggable {
    z-index: 2;
    cursor: grab;
    touch-action: none;
  }

  &--compact-grip {
    min-width: 16px;
    opacity: 0.32;
  }

  .pin-dot {
    width: 5px;
    height: 5px;
    border-radius: 999px;
    background: var(--tape-orange);
  }

  .slot-glyph {
    position: relative;
    display: inline-flex;
    align-items: center;
    justify-content: center;
    min-width: 16px;
    height: 15px;
  }

  .slot-num {
    transition: opacity var(--motion-fast) var(--ease-out);
  }

  .slot-grip {
    position: absolute;
    inset: 0;
    margin: auto;
    width: 12px;
    height: 12px;
    opacity: 0;
    pointer-events: none;
    transition: opacity var(--motion-fast) var(--ease-out);
  }

  .slot-grip-always {
    width: 12px;
    height: 12px;
  }
}

.tape-card:hover .tape-slot,
.tape-card:focus-within .tape-slot {
  color: var(--tape-orange);
  opacity: 1;
}

.tape-card--sortable:hover .tape-slot--draggable,
.tape-card--sortable:focus-within .tape-slot--draggable {
  .slot-num {
    opacity: 0;
  }

  .slot-grip {
    opacity: 1;
  }
}

/* Floating drag ghost card */
.tape-drag-ghost {
  position: fixed;
  top: 0;
  left: 0;
  z-index: 9999;
  pointer-events: none;
  display: flex;
  align-items: center;
  gap: 13px;
  padding: 9px 12px 9px 10px;
  box-sizing: border-box;
  border-radius: 8px;
  background: var(--housing-elev);
  border: 1px solid var(--tape-orange);
  box-shadow: 0 14px 32px oklch(10% 0.006 55 / 0.42);
  will-change: transform;

  .tape-slot {
    color: var(--tape-orange);
    opacity: 1;
  }

  .ghost-grip {
    width: 12px;
    height: 12px;
  }

  .tape-cover-wrap--ghost {
    pointer-events: none;
  }

  .tape-title--ghost {
    &::after {
      display: none;
    }
  }

  .ghost-status {
    flex: none;
    display: inline-flex;
    align-items: center;
    justify-content: flex-end;
    min-width: 48px;
  }

  .ghost-slot-idx {
    font-size: 11px;
    color: var(--ink-soft);
    letter-spacing: 0.08em;
  }

  .ghost-pin-badge {
    display: inline-flex;
    align-items: center;
    gap: 4px;
    padding: 2px 6px;
    border-radius: 4px;
    font-size: 10px;
    font-weight: 600;
    letter-spacing: 0.08em;

    :deep(.svg-icon) {
      width: 10px;
      height: 10px;
    }

    &--on {
      background: var(--tape-orange);
      color: var(--tape-orange-ink);
    }

    &--off {
      background: var(--housing-base);
      color: var(--ink-mid);
      border: 1px solid var(--housing-divider);
    }
  }
}

/* 56x56 Cover Mosaic Frame */
.tape-cover-wrap {
  position: relative;
  flex: none;
  width: 56px;
  height: 56px;
  z-index: 1;
}

.tape-cover {
  width: 100%;
  height: 100%;
  border-radius: 6px;
  border: 1px solid var(--housing-hairline);
  background: var(--housing-elev);
  overflow: hidden;
  box-sizing: border-box;

  &--mosaic {
    display: grid;
    grid-template-columns: repeat(2, minmax(0, 1fr));
    grid-template-rows: repeat(2, minmax(0, 1fr));
    gap: 1px;
    background: var(--housing-divider);
  }

  &--empty {
    display: flex;
    align-items: center;
    justify-content: center;
    background: var(--housing-divider);
  }
}

.tape-cover-img {
  width: 100%;
  height: 100%;
  min-width: 0;
  min-height: 0;
  object-fit: cover;
  display: block;
  user-select: none;
}

.tape-cover-blank {
  display: flex;
  align-items: center;
  gap: 8px;

  .reel {
    width: 12px;
    height: 12px;
    border-radius: 999px;
    border: 1.5px solid var(--ink-faint);
    box-sizing: border-box;
  }
}

.tape-play-overlay {
  position: absolute;
  inset: 0;
  display: flex;
  align-items: center;
  justify-content: center;
  border-radius: 6px;
  background: oklch(18% 0.006 55 / 0.52);
  opacity: 0;
  cursor: pointer;
  transition: opacity var(--motion-fast) var(--ease-out);

  .tape-play-btn {
    display: inline-flex;
    align-items: center;
    justify-content: center;
    width: 28px;
    height: 28px;
    border-radius: 999px;
    background: var(--tape-orange);
    color: var(--tape-orange-ink);
    transform: scale(0.88);
    transition: transform var(--motion-fast) var(--ease-out),
      background-color var(--motion-fast) var(--ease-out);

    :deep(.svg-icon) {
      width: 11px;
      height: 11px;
      margin-left: 2px;
    }
  }

  &:hover .tape-play-btn {
    background: var(--tape-orange-bright);
    transform: scale(1);
  }

  &:focus-visible {
    opacity: 1;
    outline: 2px solid var(--tape-orange);
    outline-offset: 2px;
  }
}

.tape-card:hover .tape-play-overlay,
.tape-card:focus-within .tape-play-overlay {
  opacity: 1;

  .tape-play-btn {
    transform: scale(1);
  }
}

/* Text body: 3 clean lines matching the 56px cover height */
.tape-body {
  flex: 1;
  min-width: 0;
  display: flex;
  flex-direction: column;
  justify-content: center;
  gap: 2px;
}

.tape-title-line {
  display: flex;
  align-items: center;
  gap: 8px;
  min-width: 0;
}

.tape-title {
  font-family: var(--font-sans);
  font-size: 15px;
  font-weight: 600;
  line-height: 1.3;
  letter-spacing: -0.008em;
  color: var(--ink-strong);
  white-space: nowrap;
  overflow: hidden;
  text-overflow: ellipsis;
  min-width: 0;

  /* Stretched link over main row; interactive controls stay at z-index >= 1 */
  &::after {
    content: '';
    position: absolute;
    inset: 0;
    z-index: 0;
  }

  &:hover {
    text-decoration: none;
  }

  &:focus-visible {
    outline: 2px solid var(--tape-orange);
    outline-offset: 2px;
    border-radius: 3px;
  }
}

.tape-rename-input {
  position: relative;
  z-index: 2;
  width: 100%;
  box-sizing: border-box;
  font-family: var(--font-sans);
  font-size: 14px;
  font-weight: 600;
  line-height: 1.35;
  padding: 2px 6px;
  color: var(--ink-strong);
  background: var(--housing-base);
  border: 1px solid var(--tape-orange);
  border-radius: 4px;
  outline: none;
}

.tape-tags {
  position: relative;
  z-index: 1;
  display: inline-flex;
  align-items: center;
  gap: 4px;
  flex-shrink: 0;
}

.tape-tag {
  padding: 1px 5px;
  border-radius: 3px;
  font-size: 9.5px;
  font-weight: 500;
  letter-spacing: 0.08em;
  line-height: 1.4;
  color: var(--ink-soft);
  background: var(--housing-base);
  border: 1px solid var(--housing-hairline);
  cursor: pointer;
  transition: color var(--motion-fast) var(--ease-out),
    border-color var(--motion-fast) var(--ease-out),
    background-color var(--motion-fast) var(--ease-out);

  &:hover {
    color: var(--ink-strong);
    border-color: var(--ink-soft);
    background: var(--housing-divider);
  }
}

.tape-subtitle {
  font-family: var(--font-sans);
  font-size: 12.5px;
  line-height: 1.35;
  color: var(--ink-mid);
  white-space: nowrap;
  overflow: hidden;
  text-overflow: ellipsis;
}

.tape-artists {
  font-family: var(--font-sans);
  font-size: 11.5px;
  line-height: 1.3;
  color: var(--ink-soft);
  white-space: nowrap;
  overflow: hidden;
  text-overflow: ellipsis;
}

.tape-match {
  display: flex;
  align-items: center;
  gap: 6px;
  min-width: 0;

  .match-label {
    flex: none;
    font-size: 9.5px;
    letter-spacing: 0.08em;
    color: var(--tape-orange);
  }

  .match-text {
    font-family: var(--font-sans);
    font-size: 11.5px;
    line-height: 1.3;
    color: var(--ink-strong);
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
  }
}

/* Right stats / hover actions */
.tape-end {
  position: relative;
  z-index: 1;
  flex: none;
  display: flex;
  align-items: center;
  justify-content: flex-end;
  min-width: 56px;
  height: 36px;
}

.tape-stats {
  display: flex;
  flex-direction: column;
  align-items: flex-end;
  gap: 2px;
  font-variant-numeric: tabular-nums;
  transition: opacity var(--motion-fast) var(--ease-out);

  .stat-tracks {
    font-size: 11.5px;
    color: var(--ink-mid);
    letter-spacing: 0.04em;
  }

  .stat-dur {
    font-size: 10px;
    color: var(--ink-soft);
    opacity: 0.8;
    letter-spacing: 0.06em;
  }
}

.tape-actions {
  position: absolute;
  right: 0;
  display: inline-flex;
  align-items: center;
  gap: 4px;
  opacity: 0;
  pointer-events: none;
  transition: opacity var(--motion-fast) var(--ease-out);
}

.tape-card:hover .tape-stats,
.tape-card:focus-within .tape-stats,
.tape-card--expanded .tape-stats {
  opacity: 0;
}

.tape-card:hover .tape-actions,
.tape-card:focus-within .tape-actions,
.tape-card--expanded .tape-actions {
  opacity: 1;
  pointer-events: auto;
}

.tape-icon-btn {
  display: inline-flex;
  align-items: center;
  justify-content: center;
  width: 26px;
  height: 26px;
  border-radius: 5px;
  background: var(--housing-base);
  border: 1px solid var(--housing-hairline);
  color: var(--ink-soft);
  cursor: pointer;
  transition: color var(--motion-fast) var(--ease-out),
    border-color var(--motion-fast) var(--ease-out),
    background-color var(--motion-fast) var(--ease-out);

  :deep(.svg-icon) {
    width: 12px;
    height: 12px;
  }

  &:hover {
    color: var(--ink-strong);
    border-color: var(--ink-soft);
    background: var(--housing-divider);
  }

  &.active {
    color: var(--tape-orange);
    border-color: var(--tape-orange);
  }
}

/* Non-intrusive hover peek tooltip below card */
.tape-hover-peek {
  position: absolute;
  left: 12px;
  right: 12px;
  top: calc(100% + 4px);
  z-index: 30;
  pointer-events: none;
  padding: 10px 12px;
  border-radius: 7px;
  background: var(--housing-elev);
  border: 1px solid var(--housing-divider);
  box-shadow: 0 10px 26px oklch(10% 0.005 55 / 0.55);

  .peek-desc {
    margin: 0 0 8px;
    font-family: var(--font-sans);
    font-size: 12px;
    line-height: 1.45;
    color: var(--ink-mid);
    display: -webkit-box;
    -webkit-line-clamp: 2;
    -webkit-box-orient: vertical;
    overflow: hidden;
  }

  .peek-tracks {
    list-style: none;
    margin: 0;
    padding: 0;
    display: flex;
    flex-direction: column;
    gap: 3px;
  }

  .peek-track {
    display: flex;
    align-items: baseline;
    gap: 8px;
    font-size: 11.5px;
    min-width: 0;

    .peek-idx {
      flex: none;
      font-size: 10px;
      color: var(--ink-faint);
    }

    .peek-name {
      font-family: var(--font-sans);
      color: var(--ink-strong);
      white-space: nowrap;
      overflow: hidden;
      text-overflow: ellipsis;
      min-width: 0;
    }

    .peek-artist {
      flex: none;
      max-width: 42%;
      margin-left: auto;
      font-family: var(--font-sans);
      font-size: 11px;
      color: var(--ink-soft);
      white-space: nowrap;
      overflow: hidden;
      text-overflow: ellipsis;
    }
  }
}

/* Expanded inline Liner Notes drawer */
.tape-drawer {
  padding: 10px 14px 12px 45px;
  border-top: 1px solid var(--housing-hairline);

  .drawer-desc {
    margin: 0 0 10px;
    font-family: var(--font-sans);
    font-size: 12.5px;
    line-height: 1.5;
    color: var(--ink-mid);
  }

  .drawer-tracks {
    list-style: none;
    margin: 0 0 10px;
    padding: 0;
    display: flex;
    flex-direction: column;
    gap: 2px;
  }

  .drawer-track {
    display: flex;
    align-items: center;
    gap: 8px;
    padding: 4px 6px;
    border-radius: 4px;
    cursor: pointer;
    transition: background-color var(--motion-fast) var(--ease-out);

    &:hover {
      background: var(--housing-divider);

      .drawer-track-idx {
        color: var(--tape-orange);
      }
    }

    .drawer-track-idx {
      flex: none;
      font-size: 10.5px;
      color: var(--ink-faint);
    }

    .drawer-track-name {
      font-family: var(--font-sans);
      font-size: 12.5px;
      color: var(--ink-strong);
      white-space: nowrap;
      overflow: hidden;
      text-overflow: ellipsis;
      min-width: 0;
    }

    .drawer-track-artist {
      flex: none;
      max-width: 40%;
      margin-left: auto;
      font-family: var(--font-sans);
      font-size: 11.5px;
      color: var(--ink-soft);
      white-space: nowrap;
      overflow: hidden;
      text-overflow: ellipsis;
    }
  }

  .drawer-foot {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 10px;
    padding-top: 4px;
  }

  .drawer-foot-left {
    display: flex;
    align-items: center;
    gap: 6px;
  }

  .drawer-mini-btn {
    display: inline-flex;
    align-items: center;
    gap: 5px;
    padding: 4px 9px;
    border-radius: 4px;
    font-size: 10.5px;
    letter-spacing: 0.08em;
    color: var(--ink-mid);
    background: var(--housing-base);
    border: 1px solid var(--housing-hairline);
    cursor: pointer;
    transition: color var(--motion-fast) var(--ease-out),
      border-color var(--motion-fast) var(--ease-out);

    :deep(.svg-icon) {
      width: 11px;
      height: 11px;
    }

    &:hover {
      color: var(--ink-strong);
      border-color: var(--ink-soft);
    }
  }

  .drawer-open-link {
    font-size: 11px;
    letter-spacing: 0.08em;
    color: var(--ink-soft);
    transition: color var(--motion-fast) var(--ease-out);

    &:hover {
      color: var(--tape-orange);
      text-decoration: none;
    }
  }
}

/* Inline Tag Editor */
.tape-tag-editor {
  padding: 10px 14px 12px 45px;
  border-top: 1px solid var(--housing-hairline);
  display: flex;
  flex-direction: column;
  gap: 8px;

  .tag-editor-head {
    display: flex;
    align-items: center;
    justify-content: space-between;
  }

  .tag-editor-label {
    font-size: 10.5px;
    letter-spacing: 0.1em;
    color: var(--ink-soft);
  }

  .tag-editor-reset {
    font-size: 10px;
    letter-spacing: 0.08em;
    color: var(--ink-soft);
    background: transparent;
    border: none;
    cursor: pointer;
    padding: 2px 4px;

    &:hover {
      color: var(--ink-strong);
    }
  }

  .tag-presets {
    display: flex;
    flex-wrap: wrap;
    gap: 5px;
  }

  .tag-preset-btn {
    padding: 3px 8px;
    border-radius: 4px;
    font-size: 10.5px;
    letter-spacing: 0.08em;
    color: var(--ink-mid);
    background: var(--housing-base);
    border: 1px solid var(--housing-hairline);
    cursor: pointer;
    transition: color var(--motion-fast) var(--ease-out),
      border-color var(--motion-fast) var(--ease-out),
      background-color var(--motion-fast) var(--ease-out);

    &:hover {
      color: var(--ink-strong);
      border-color: var(--ink-soft);
    }

    &.on {
      background: var(--tape-orange);
      color: var(--tape-orange-ink);
      border-color: var(--tape-orange);
    }
  }

  .tag-editor-row {
    display: flex;
    align-items: center;
    gap: 6px;
  }

  .tag-custom-input {
    flex: 1;
    min-width: 0;
    height: 28px;
    padding: 0 8px;
    border-radius: 4px;
    border: 1px solid var(--housing-hairline);
    background: var(--housing-base);
    color: var(--ink-strong);
    font-family: var(--font-sans);
    font-size: 12px;
    outline: none;

    &:focus {
      border-color: var(--tape-orange);
    }
  }

  .tag-save-btn {
    height: 28px;
    padding: 0 10px;
    border-radius: 4px;
    border: none;
    background: var(--tape-orange);
    color: var(--tape-orange-ink);
    font-size: 10.5px;
    font-weight: 600;
    letter-spacing: 0.08em;
    cursor: pointer;

    &:hover {
      background: var(--tape-orange-bright);
    }
  }

  .tag-cancel-btn {
    height: 28px;
    width: 28px;
    border-radius: 4px;
    border: 1px solid var(--housing-hairline);
    background: var(--housing-base);
    color: var(--ink-soft);
    font-size: 11px;
    cursor: pointer;

    &:hover {
      color: var(--ink-strong);
    }
  }
}

@media (max-width: 640px) {
  .tape-main-row {
    gap: 10px;
    padding: 8px 8px;
  }

  .tape-slot {
    display: none;
  }

  .tape-cover-wrap {
    width: 48px;
    height: 48px;
  }

  .tape-hover-peek {
    display: none;
  }

  .tape-drawer,
  .tape-tag-editor {
    padding-left: 12px;
  }
}
</style>
