<template>
  <div ref="listRoot" class="track-list">
    <ContextMenu ref="menu" @close-menu="closeMenu">
      <template v-if="hasSelection">
        <div class="item-info">
          <div class="info">
            <div class="title">{{
              $t('contextMenu.selectedNSongs', { n: selectedIndexes.length })
            }}</div>
          </div>
        </div>
        <hr />
        <div class="item" @click="addSelectionToQueue">{{
          $t('contextMenu.addToQueue')
        }}</div>
        <div
          v-show="type !== 'cloudDisk'"
          class="item"
          @click="addSelectionToPlaylist"
          >{{ $t('contextMenu.addToPlaylist') }}</div
        >
        <div
          v-if="extraContextMenuItem.includes('removeTrackFromPlaylist')"
          class="item"
          @click="removeSelectionFromPlaylist"
          >{{ $t('contextMenu.removeFromPlaylist') }}</div
        >
        <hr />
        <div class="item" @click="clearSelection">{{
          $t('contextMenu.clearSelection')
        }}</div>
      </template>
      <template v-else>
        <div v-show="type !== 'cloudDisk'" class="item-info">
          <img
            :src="resizeImage(rightClickedTrackComputed.al?.picUrl, 96)"
            loading="lazy"
            @error="handleCoverError"
          />
          <div class="info">
            <div class="title">{{ rightClickedTrackComputed.name }}</div>
            <div class="subtitle">{{
              rightClickedTrackComputed.ar?.[0]?.name || ''
            }}</div>
          </div>
        </div>
        <hr v-show="type !== 'cloudDisk'" />
        <div class="item" @click="play">{{ $t('contextMenu.play') }}</div>
        <div class="item" @click="addToQueue">{{
          $t('contextMenu.addToQueue')
        }}</div>
        <div
          v-if="extraContextMenuItem.includes('removeTrackFromQueue')"
          class="item"
          @click="removeTrackFromQueue"
          >从队列删除</div
        >
        <hr v-show="type !== 'cloudDisk'" />
        <div
          v-show="!isRightClickedTrackLiked && type !== 'cloudDisk'"
          class="item"
          @click="like"
        >
          {{ $t('contextMenu.saveToMyLikedSongs') }}
        </div>
        <div
          v-show="isRightClickedTrackLiked && type !== 'cloudDisk'"
          class="item"
          @click="like"
        >
          {{ $t('contextMenu.removeFromMyLikedSongs') }}
        </div>
        <div
          v-if="extraContextMenuItem.includes('removeTrackFromPlaylist')"
          class="item"
          @click="removeTrackFromPlaylist"
          >从歌单中删除</div
        >
        <div
          v-show="type !== 'cloudDisk'"
          class="item"
          @click="addTrackToPlaylist"
          >{{ $t('contextMenu.addToPlaylist') }}</div
        >
        <div v-show="type !== 'cloudDisk'" class="item" @click="copyLink">{{
          $t('contextMenu.copyUrl')
        }}</div>
        <div
          v-show="
            type !== 'cloudDisk' &&
            isNavigableAlbumId(
              (rightClickedTrackComputed.al || rightClickedTrackComputed.album)
                ?.id
            )
          "
          class="item"
          @click="goToAlbum"
          >{{ $t('contextMenu.goToAlbum') }}</div
        >
        <div
          v-if="extraContextMenuItem.includes('removeTrackFromCloudDisk')"
          class="item"
          @click="removeTrackFromCloudDisk"
          >从云盘中删除</div
        >
      </template>
    </ContextMenu>

    <div
      ref="itemsContainer"
      :class="{ 'track-list-grid': type === 'tracklist' }"
      :style="itemsContainerStyle"
    >
      <TrackListItem
        v-for="entry in visibleEntries"
        :key="
          itemKey === 'id' ? entry.track.id : `${entry.track.id}${entry.index}`
        "
        :track-prop="entry.track"
        :track-no="entry.index + 1"
        :column-number="columnNumber"
        :highlight-playing-track="highlightPlayingTrack"
        :is-playing="isTrackPlaying(entry.track)"
        :selected="selectedSet.has(entry.index)"
        :type="type"
        :album-object="albumObject"
        :right-clicked-track-id="rightClickedTrack.id"
        @play-this-list="playThisList"
        @like-a-track="likeATrack"
        @open-menu="openMenu($event, entry.track, entry.index)"
        @dblclick="playThisList(entry.track.id || entry.track.songId)"
        @click="handleClick($event, entry.index)"
        @click.right="openMenu($event, entry.track, entry.index)"
      />
    </div>

    <transition name="slide-up">
      <div v-if="showSelectionBar" class="selection-bar">
        <span class="selection-count">{{
          $t('contextMenu.selectedNSongs', { n: selectedIndexes.length })
        }}</span>
        <button @click="addSelectionToQueue">{{
          $t('contextMenu.addToQueue')
        }}</button>
        <button v-show="type !== 'cloudDisk'" @click="addSelectionToPlaylist">{{
          $t('contextMenu.addToPlaylist')
        }}</button>
        <button
          v-if="extraContextMenuItem.includes('removeTrackFromPlaylist')"
          @click="removeSelectionFromPlaylist"
          >{{ $t('contextMenu.removeFromPlaylist') }}</button
        >
        <button class="cancel" @click="clearSelection">{{
          $t('contextMenu.clearSelection')
        }}</button>
      </div>
    </transition>
  </div>
</template>

<script>
import { mapActions, mapMutations, mapState } from 'vuex';
import { addOrRemoveTrackFromPlaylist } from '@/api/playlist';
import { cloudDiskTrackDelete } from '@/api/user';
import { resizeImage, handleCoverError } from '@/utils/filters';
import { isNavigableAlbumId } from '@/utils/playList';

import TrackListItem from '@/components/TrackListItem.vue';
import ContextMenu from '@/components/ContextMenu.vue';
import { locale } from '@/locale';

// 窗口虚拟滚动参数：列表超过阈值后只挂载视口内及上下缓冲区的行，
// 无论歌单 2,000 首还是 10,000 首，常驻 DOM 节点都保持恒定几十行。
const VIRTUAL_THRESHOLD = 40;
const OVERSCAN_ROWS = 8;
const INITIAL_WINDOW_ROWS = 28;

function defaultRowHeightForType(type) {
  if (type === 'album') return 60;
  return 64;
}

export default {
  name: 'TrackList',
  components: {
    TrackListItem,
    ContextMenu,
  },
  inject: {
    getMainRef: { default: null },
  },
  props: {
    tracks: {
      type: Array,
      default: () => {
        return [];
      },
    },
    type: {
      type: String,
      default: 'tracklist',
    }, // tracklist | album | playlist | cloudDisk
    id: {
      type: [Number, String],
      default: 0,
    },
    dbclickTrackFunc: {
      type: String,
      default: 'default',
    },
    albumObject: {
      type: Object,
      default: () => {
        return {
          artist: {
            name: '',
          },
        };
      },
    },
    extraContextMenuItem: {
      type: Array,
      default: () => {
        return [];
      },
    },
    columnNumber: {
      type: Number,
      default: 1,
    },
    highlightPlayingTrack: {
      type: Boolean,
      default: true,
    },
    itemKey: {
      type: String,
      default: 'id',
    },
  },
  data() {
    return {
      rightClickedTrack: {
        id: 0,
        name: '',
        ar: [{ name: '' }],
        al: { picUrl: '' },
      },
      rightClickedTrackIndex: -1,
      selectedIndexes: [],
      lastClickedIndex: -1,
      listStyles: {},
      startIndex: 0,
      endIndex: 0,
      rowHeight: defaultRowHeightForType(this.type),
      scrollRafId: null,
    };
  },
  computed: {
    ...mapState(['liked', 'player']),
    // 整个列表只在这里订阅 currentTrack。以前是每个 TrackListItem 自己去问
    // store，换一首歌就让上千个子组件全部失效重渲染，而真正变的只有两行。
    playingTrackId() {
      return this.player.currentTrack?.id ?? 0;
    },
    isVirtual() {
      return (
        this.tracks.length > VIRTUAL_THRESHOLD &&
        !(this.type === 'tracklist' && this.columnNumber > 1)
      );
    },
    topSpacerPx() {
      if (!this.isVirtual) return 0;
      return this.startIndex * this.rowHeight;
    },
    bottomSpacerPx() {
      if (!this.isVirtual) return 0;
      return Math.max(0, (this.tracks.length - this.endIndex) * this.rowHeight);
    },
    itemsContainerStyle() {
      const style = {};
      if (this.type === 'tracklist') {
        style['--track-cols'] = this.columnNumber;
      }
      if (this.isVirtual) {
        style.paddingTop = `${this.topSpacerPx}px`;
        style.paddingBottom = `${this.bottomSpacerPx}px`;
      }
      return style;
    },
    visibleEntries() {
      const total = this.tracks.length;
      const start = this.isVirtual ? Math.max(0, Math.min(this.startIndex, total)) : 0;
      const end = this.isVirtual
        ? Math.max(start, Math.min(this.endIndex, total))
        : total;
      const entries = new Array(end - start);
      for (let i = start; i < end; i++) {
        entries[i - start] = { track: this.tracks[i], index: i };
      }
      return entries;
    },
    visibleTracks() {
      return this.visibleEntries.map(e => e.track);
    },
    selectedSet() {
      return new Set(this.selectedIndexes);
    },
    hasSelection() {
      return this.selectedIndexes.length > 1;
    },
    showSelectionBar() {
      const allowedRoutes = ['playlist', 'album', 'likedSongs', 'dailySongs'];
      return this.hasSelection && allowedRoutes.includes(this.$route.name);
    },
    selectedTracks() {
      return this.selectedIndexes.map(i => this.tracks[i]).filter(Boolean);
    },
    isRightClickedTrackLiked() {
      return this.liked.songs.includes(this.rightClickedTrack?.id);
    },
    rightClickedTrackComputed() {
      return this.type === 'cloudDisk'
        ? {
            id: 0,
            name: '',
            ar: [{ name: '' }],
            al: { picUrl: '' },
          }
        : this.rightClickedTrack;
    },
  },
  watch: {
    tracks: {
      immediate: true,
      handler(tracks) {
        const total = Array.isArray(tracks) ? tracks.length : 0;
        if (this.selectedIndexes.length > 0) {
          const valid = this.selectedIndexes.filter(i => i >= 0 && i < total);
          if (valid.length !== this.selectedIndexes.length) {
            this.selectedIndexes = valid;
          }
        }
        if (total <= VIRTUAL_THRESHOLD || (this.type === 'tracklist' && this.columnNumber > 1)) {
          this.startIndex = 0;
          this.endIndex = total;
          return;
        }
        if (!this.$refs?.listRoot) {
          this.startIndex = 0;
          this.endIndex = Math.min(total, INITIAL_WINDOW_ROWS);
          return;
        }
        this.updateVisibleRange();
        this.$nextTick(() => this.measureRowHeight());
      },
    },
    type(nextType) {
      this.rowHeight = defaultRowHeightForType(nextType);
      this.updateVisibleRange();
      this.$nextTick(() => this.measureRowHeight());
    },
  },
  created() {
    this._scrollParent = null;
    this._resizeObserver = null;
    this._keydownBound = false;
    this.bindKeydown();
  },
  mounted() {
    this.attachScrollListeners();
    this.updateVisibleRange();
    this.$nextTick(() => this.measureRowHeight());
  },
  activated() {
    this.bindKeydown();
    this.attachScrollListeners();
    this.updateVisibleRange();
    this.$nextTick(() => this.measureRowHeight());
  },
  deactivated() {
    this.unbindKeydown();
    this.detachScrollListeners();
  },
  beforeUnmount() {
    this.unbindKeydown();
    this.detachScrollListeners();
  },
  methods: {
    ...mapMutations(['updateModal']),
    ...mapActions(['nextTrack', 'showToast', 'likeATrack']),
    resizeImage,
    handleCoverError,
    isNavigableAlbumId,
    isTrackPlaying(track) {
      // cloudDisk 的条目把真实歌曲藏在 simpleSong 里
      const id = this.type === 'cloudDisk' ? track.simpleSong?.id : track.id;
      return id !== undefined && id === this.playingTrackId;
    },
    // --- 窗口虚拟滚动 ---
    bindKeydown() {
      if (this._keydownBound) return;
      this._keydownBound = true;
      document.addEventListener('keydown', this.handleKeydown);
    },
    unbindKeydown() {
      if (!this._keydownBound) return;
      this._keydownBound = false;
      document.removeEventListener('keydown', this.handleKeydown);
    },
    resolveScrollParent() {
      const rootEl = this.$refs.listRoot || this.$el;
      const main =
        typeof this.getMainRef === 'function' ? this.getMainRef() : null;
      if (main && rootEl && typeof main.contains === 'function' && main.contains(rootEl)) {
        return main;
      }
      if (typeof window === 'undefined' || !rootEl) {
        return typeof window !== 'undefined' ? window : null;
      }
      let cur = rootEl.parentElement;
      while (cur && cur !== document.body && cur !== document.documentElement) {
        const style = window.getComputedStyle(cur);
        const overflowY = style?.overflowY || style?.overflow || '';
        if (/(auto|scroll|overlay)/.test(overflowY)) {
          return cur;
        }
        cur = cur.parentElement;
      }
      return window;
    },
    attachScrollListeners() {
      const nextParent = this.resolveScrollParent();
      if (this._scrollParent !== nextParent) {
        this.detachScrollListeners();
        this._scrollParent = nextParent;
        if (this._scrollParent && typeof this._scrollParent.addEventListener === 'function') {
          this._scrollParent.addEventListener('scroll', this.onScroll, {
            passive: true,
          });
        }
        if (typeof window !== 'undefined') {
          window.addEventListener('resize', this.onResize, { passive: true });
        }
      }
      if (
        !this._resizeObserver &&
        typeof ResizeObserver !== 'undefined' &&
        this.$refs.listRoot
      ) {
        this._resizeObserver = new ResizeObserver(() => {
          this.measureRowHeight();
          this.scheduleRangeUpdate();
        });
        this._resizeObserver.observe(this.$refs.listRoot);
        if (
          this._scrollParent &&
          this._scrollParent !== window &&
          this._scrollParent instanceof Element
        ) {
          this._resizeObserver.observe(this._scrollParent);
        }
      }
    },
    detachScrollListeners() {
      if (this.scrollRafId !== null) {
        cancelAnimationFrame(this.scrollRafId);
        this.scrollRafId = null;
      }
      if (
        this._scrollParent &&
        typeof this._scrollParent.removeEventListener === 'function'
      ) {
        this._scrollParent.removeEventListener('scroll', this.onScroll);
      }
      this._scrollParent = null;
      if (typeof window !== 'undefined') {
        window.removeEventListener('resize', this.onResize);
      }
      if (this._resizeObserver) {
        this._resizeObserver.disconnect();
        this._resizeObserver = null;
      }
    },
    onScroll() {
      if (!this.isVirtual) return;
      this.scheduleRangeUpdate();
    },
    onResize() {
      if (!this.isVirtual) return;
      this.measureRowHeight();
      this.scheduleRangeUpdate();
    },
    scheduleRangeUpdate() {
      if (this.scrollRafId !== null) return;
      this.scrollRafId = requestAnimationFrame(() => {
        this.scrollRafId = null;
        this.updateVisibleRange();
      });
    },
    measureRowHeight() {
      const container = this.$refs.itemsContainer;
      if (!container) return;
      const children = container.children;
      if (!children || children.length === 0) return;
      const firstRect = children[0].getBoundingClientRect?.();
      if (!firstRect || firstRect.height < 32 || firstRect.height > 160) return;
      let measured = 0;
      if (children.length >= 2) {
        const secondRect = children[1].getBoundingClientRect?.();
        if (secondRect && secondRect.top > firstRect.top) {
          measured = secondRect.top - firstRect.top;
        }
      }
      if (!measured) {
        measured = firstRect.height + (this.type === 'tracklist' ? 4 : 0);
      }
      measured = Math.round(measured);
      if (measured >= 36 && measured <= 160 && Math.abs(measured - this.rowHeight) >= 1) {
        this.rowHeight = measured;
        this.updateVisibleRange();
      }
    },
    updateVisibleRange() {
      const total = this.tracks.length;
      if (!this.isVirtual) {
        if (this.startIndex !== 0) this.startIndex = 0;
        if (this.endIndex !== total) this.endIndex = total;
        return;
      }
      const scrollParent = this._scrollParent || this.resolveScrollParent();
      const rootEl = this.$refs.listRoot;
      let viewportHeight =
        typeof window !== 'undefined' ? window.innerHeight || 800 : 800;
      let offsetIntoList = 0;

      if (scrollParent && scrollParent !== window) {
        if (scrollParent.clientHeight > 0) {
          viewportHeight = scrollParent.clientHeight;
        }
        const listRect = rootEl?.getBoundingClientRect?.();
        const parentRect = scrollParent.getBoundingClientRect?.();
        if (
          listRect &&
          parentRect &&
          (listRect.height > 0 || parentRect.height > 0)
        ) {
          offsetIntoList = parentRect.top - listRect.top;
        } else {
          offsetIntoList = Math.max(
            0,
            (scrollParent.scrollTop || 0) - (rootEl?.offsetTop || 0)
          );
        }
      } else if (rootEl) {
        const listRect = rootEl.getBoundingClientRect?.();
        if (listRect && listRect.height > 0) {
          offsetIntoList = -listRect.top;
        } else if (typeof window !== 'undefined') {
          offsetIntoList = Math.max(0, (window.scrollY || 0) - (rootEl.offsetTop || 0));
        }
      }

      const stride = this.rowHeight || defaultRowHeightForType(this.type);
      const clampedOffset = Math.max(0, offsetIntoList);
      const visibleCount = Math.max(1, Math.ceil(viewportHeight / stride));
      const maxRawStart = Math.max(0, total - visibleCount);
      const rawStart = Math.min(Math.floor(clampedOffset / stride), maxRawStart);
      const nextStart = Math.max(0, rawStart - OVERSCAN_ROWS);
      const nextEnd = Math.min(total, rawStart + visibleCount + OVERSCAN_ROWS);

      if (nextStart !== this.startIndex) {
        this.startIndex = nextStart;
      }
      if (nextEnd !== this.endIndex) {
        this.endIndex = nextEnd;
      }
    },
    // --- 键盘快捷键 ---
    handleKeydown(e) {
      if (e.target.tagName === 'INPUT') return;
      if (e.key === 'Escape' && this.hasSelection) {
        this.clearSelection();
      }
      if ((e.ctrlKey || e.metaKey) && e.key === 'a' && this.tracks.length) {
        e.preventDefault();
        this.selectedIndexes = this.tracks.map((_, i) => i);
      }
    },
    // --- 选择逻辑 ---
    handleClick(e, index) {
      if (e.target && e.target.closest('a, button')) {
        return;
      }
      if (e.shiftKey) {
        // Shift+click: 从锚点到当前的范围替换选中（不追加）
        e.preventDefault();
        const anchor =
          this.lastClickedIndex !== -1 ? this.lastClickedIndex : index;
        const start = Math.min(anchor, index);
        const end = Math.max(anchor, index);
        const range = [];
        for (let i = start; i <= end; i++) {
          range.push(i);
        }
        this.selectedIndexes = range;
        // 不更新 lastClickedIndex，锚点保持不变
      } else if (e.ctrlKey || e.metaKey) {
        // Ctrl+click: 切换单个
        const pos = this.selectedIndexes.indexOf(index);
        if (pos === -1) {
          this.selectedIndexes.push(index);
        } else {
          this.selectedIndexes.splice(pos, 1);
        }
        this.lastClickedIndex = index;
      } else {
        // 普通点击: 选中当前这一首，清除其他
        this.selectedIndexes = [index];
        this.lastClickedIndex = index;
        // 在搜索结果 / 歌手热门 / 播放历史等网格列表，或移动端触控屏上，单击直接播放
        const isTouch =
          typeof window !== 'undefined' &&
          (window.matchMedia?.('(hover: none) and (pointer: coarse)')
            ?.matches ||
            window.innerWidth <= 768);
        if (this.type === 'tracklist' || isTouch) {
          const track = this.tracks[index];
          if (track) {
            this.playThisList(track.id || track.songId);
          }
        }
      }
    },
    clearSelection() {
      this.selectedIndexes = [];
      this.lastClickedIndex = -1;
    },
    // --- 右键菜单 ---
    openMenu(e, track, index = -1) {
      if (this.hasSelection && !this.selectedIndexes.includes(index)) {
        this.clearSelection();
      }
      this.rightClickedTrack = track;
      this.rightClickedTrackIndex = index;
      this.$refs.menu.openMenu(e);
    },
    closeMenu() {
      this.rightClickedTrack = {
        id: 0,
        name: '',
        ar: [{ name: '' }],
        al: { picUrl: '' },
      };
      this.rightClickedTrackIndex = -1;
    },
    // --- 播放 ---
    playThisList(trackID) {
      if (this.dbclickTrackFunc === 'default') {
        this.playThisListDefault(trackID);
      } else if (this.dbclickTrackFunc === 'none') {
        // do nothing
      } else if (this.dbclickTrackFunc === 'playTrackOnListByID') {
        this.player.playTrackOnListByID(trackID);
      } else if (this.dbclickTrackFunc === 'playPlaylistByID') {
        this.player.playPlaylistByID(this.id, trackID);
      } else if (this.dbclickTrackFunc === 'playAList') {
        let trackIDs = this.tracks.map(t => t.id || t.songId);
        this.player.replacePlaylist(trackIDs, this.id, 'artist', trackID);
      } else if (this.dbclickTrackFunc === 'dailyTracks') {
        let trackIDs = this.tracks.map(t => t.id);
        this.player.replacePlaylist(trackIDs, '/daily/songs', 'url', trackID);
      } else if (this.dbclickTrackFunc === 'playCloudDisk') {
        let trackIDs = this.tracks.map(t => t.id || t.songId);
        this.player.replacePlaylist(trackIDs, this.id, 'cloudDisk', trackID);
      }
    },
    playThisListDefault(trackID) {
      if (this.type === 'playlist') {
        this.player.playPlaylistByID(this.id, trackID);
      } else if (this.type === 'album') {
        this.player.playAlbumByID(this.id, trackID);
      } else if (this.type === 'tracklist') {
        let trackIDs = this.tracks.map(t => t.id);
        this.player.replacePlaylist(trackIDs, this.id, 'artist', trackID);
      }
    },
    // --- 单曲操作 ---
    play() {
      this.player.addTrackToPlayNext(this.rightClickedTrack.id, true);
    },
    addToQueue() {
      this.player.addTrackToPlayNext(this.rightClickedTrack.id);
    },
    like() {
      this.likeATrack(this.rightClickedTrack.id);
    },
    addTrackToPlaylist() {
      this.updateModal({
        modalName: 'addTrackToPlaylistModal',
        key: 'show',
        value: true,
      });
      this.updateModal({
        modalName: 'addTrackToPlaylistModal',
        key: 'selectedTrackID',
        value: this.rightClickedTrack.id,
      });
    },
    removeTrackFromPlaylist() {
      if (confirm(`确定要从歌单删除 ${this.rightClickedTrack.name}？`)) {
        let trackID = this.rightClickedTrack.id;
        addOrRemoveTrackFromPlaylist({
          op: 'del',
          pid: this.id,
          tracks: trackID,
        }).then(data => {
          this.showToast(
            data.body.code === 200
              ? locale.t('toast.removedFromPlaylist')
              : data.body.message
          );
          if (data.body.code === 200) {
            this.$emit('remove-track', trackID);
            this.$store.dispatch('fetchLikedPlaylist');
          }
        });
      }
    },
    copyLink() {
      const url =
        this.rightClickedTrack.sourceUrl ||
        `${this.rightClickedTrack.name} - ${this.rightClickedTrack.ar?.[0]?.name || ''}`;
      navigator.clipboard
        .writeText(url)
        .then(() => {
          this.showToast(locale.t('toast.copied'));
        })
        .catch(err => {
          this.showToast(`${locale.t('toast.copyFailed')}${err}`);
        });
    },
    goToAlbum() {
      const al = this.rightClickedTrack.al || this.rightClickedTrack.album;
      if (isNavigableAlbumId(al?.id)) {
        this.$router.push({ name: 'album', params: { id: String(al.id) } });
      }
    },
    removeTrackFromQueue() {
      this.$store.state.player.removeTrackFromQueue(
        this.rightClickedTrackIndex
      );
    },
    // --- 批量操作 ---
    addSelectionToQueue() {
      this.selectedTracks.forEach(t => {
        this.player.addTrackToPlayNext(t.id || t.songId);
      });
      this.showToast(`已将 ${this.selectedTracks.length} 首歌曲添加到队列`);
      this.clearSelection();
    },
    addSelectionToPlaylist() {
      const trackIDs = this.selectedTracks.map(t => t.id || t.songId).join(',');
      this.updateModal({
        modalName: 'addTrackToPlaylistModal',
        key: 'show',
        value: true,
      });
      this.updateModal({
        modalName: 'addTrackToPlaylistModal',
        key: 'selectedTrackID',
        value: trackIDs,
      });
      this.clearSelection();
    },
    removeSelectionFromPlaylist() {
      const count = this.selectedTracks.length;
      if (confirm(`确定要从歌单删除 ${count} 首歌曲？`)) {
        const removedIds = this.selectedTracks.map(t => t.id);
        addOrRemoveTrackFromPlaylist({
          op: 'del',
          pid: this.id,
          tracks: removedIds.join(','),
        }).then(data => {
          this.showToast(
            data.body.code === 200
              ? locale.t('toast.removedFromPlaylist')
              : data.body.message
          );
          if (data.body.code === 200) {
            this.$emit('remove-tracks', removedIds);
            this.$store.dispatch('fetchLikedPlaylist');
          }
          this.clearSelection();
        });
      }
    },
    removeTrackFromCloudDisk() {
      if (confirm(`确定要从云盘删除 ${this.rightClickedTrack.songName}？`)) {
        let trackID = this.rightClickedTrack.songId;
        cloudDiskTrackDelete(trackID).then(data => {
          this.showToast(
            data.code === 200 ? '已将此歌曲从云盘删除' : data.message
          );
          let newCloudDisk = this.liked.cloudDisk.filter(
            t => t.songId !== trackID
          );
          this.$store.commit('updateLikedXXX', {
            name: 'cloudDisk',
            data: newCloudDisk,
          });
        });
      }
    },
  },
};
</script>

<style lang="scss" scoped>
.track-list {
  position: relative;
}

.track-list-grid {
  display: grid;
  gap: 4px;
  grid-template-columns: repeat(var(--track-cols, 1), minmax(0, 1fr));
}

@media (max-width: 900px) {
  .track-list-grid {
    grid-template-columns: repeat(min(var(--track-cols, 1), 2), minmax(0, 1fr));
  }
}

@media (max-width: 640px) {
  .track-list-grid {
    grid-template-columns: minmax(0, 1fr);
  }
}

.selection-bar {
  position: fixed;
  bottom: calc(var(--shell-bottom) + var(--safe-bottom) + 8px);
  left: 50%;
  transform: translateX(-50%);
  max-width: calc(100vw - 24px);
  overflow-x: auto;
  display: flex;
  align-items: center;
  gap: 12px;
  padding: 10px 20px;
  background: var(--color-secondary-bg);
  border-radius: 12px;
  box-shadow: 0 4px 16px rgba(0, 0, 0, 0.12);
  z-index: 100;
  user-select: none;

  .selection-count {
    font-size: 14px;
    font-weight: 600;
    color: var(--color-text);
    margin-right: 4px;
    white-space: nowrap;
  }

  button {
    font-size: 13px;
    font-weight: 500;
    padding: 6px 16px;
    border-radius: 8px;
    color: var(--color-text);
    background: var(--color-primary-bg-for-transparent);
    transition: 0.2s;
    white-space: nowrap;
    &:hover {
      background: var(--tape-orange);
      color: var(--tape-orange-ink);
    }
  }

  button.cancel {
    background: transparent;
    opacity: 0.68;
    &:hover {
      opacity: 1;
      background: var(--color-secondary-bg-for-transparent);
      color: var(--color-text);
    }
  }
}

.slide-up-enter-active,
.slide-up-leave-active {
  transition: all 0.3s ease;
}
.slide-up-enter-from,
.slide-up-leave-to {
  transform: translateX(-50%) translateY(20px);
  opacity: 0;
}
</style>
