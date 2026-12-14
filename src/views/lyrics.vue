<template>
  <div class="lyrics-page" :class="{ 'no-lyric': noLyric }">
      <!-- Top bar — cover thumb + meta + close -->
      <header class="lyrics-top">
        <div class="lyrics-id">
          <button class="cover-thumb" :title="album.name" @click="goToAlbum">
            <img
              v-if="imageUrl"
              :src="imageUrl"
              loading="lazy"
              @error="handleCoverError"
            />
          </button>
          <div class="lyrics-meta">
            <div class="lyrics-track">
              <router-link
                v-if="hasList()"
                :to="getListPath()"
                @click="toggleLyrics"
                >{{ currentTrack.name }}</router-link
              >
              <span v-else>{{ currentTrack.name }}</span>
            </div>
            <div class="lyrics-sub">
              <router-link
                v-if="isNavigableArtistId(artist.id)"
                :to="{ name: 'artist', params: { id: String(artist.id) } }"
                @click="toggleLyrics"
                >{{ artist.name }}</router-link
              >
              <span v-else>{{ artist.name }}</span>
              <span
                v-if="album.name && album.name !== 'unknown'"
                class="dot-sep"
                >·</span
              >
              <router-link
                v-if="isNavigableAlbumId(album.id)"
                :to="{ name: 'album', params: { id: String(album.id) } }"
                :title="album.name"
                @click="toggleLyrics"
                >{{ album.name }}</router-link
              >
              <span v-else-if="album.name && album.name !== 'unknown'">{{
                album.name
              }}</span>
            </div>
          </div>
        </div>
        <div class="lyrics-stamps mono-stamp">
          <span>{{ formatTrackTime(player.progress) || '0:00' }}</span>
          <span class="time-sep">/</span>
          <span>{{
            formatTrackTime(player.currentTrackDuration) || '0:00'
          }}</span>
        </div>
        <div class="lyrics-actions">
          <button
            v-if="!noLyric"
            class="action-btn translate-toggle-btn mono-stamp"
            :class="{ active: showLyricsTranslation, loading: translating }"
            :title="$t('lyrics.toggleTranslation')"
            @click="toggleTranslationSetting"
          >
            译
          </button>
          <button
            class="action-btn"
            :title="$t('player.like')"
            @click="likeATrack(player.currentTrack.id)"
          >
            <svg-icon
              :icon-class="player.isCurrentTrackLiked ? 'heart-solid' : 'heart'"
            />
          </button>
          <button
            class="action-btn"
            :title="$t('contextMenu.addToPlaylist')"
            @click="addToPlaylist"
          >
            <svg-icon icon-class="plus" />
          </button>
          <button
            class="action-btn fullscreen-btn"
            :title="'Fullscreen'"
            @click="fullscreen"
          >
            <svg-icon v-if="isFullscreen" icon-class="fullscreen-exit" />
            <svg-icon v-else icon-class="fullscreen" />
          </button>
          <button class="action-btn" :title="'Close'" @click="toggleLyrics">
            <svg-icon icon-class="arrow-down" />
          </button>
        </div>
      </header>

      <!-- Region label, sits like a silkscreen tag -->
      <div class="lyrics-region">
        <span class="region-label region-label--lone">Lyrics</span>
        <span v-if="translating" class="translation-status mono-stamp">{{
          $t('lyrics.translating')
        }}</span>
        <button
          v-else-if="translationFailed && showLyricsTranslation && !noLyric"
          type="button"
          class="translation-status translation-retry mono-stamp"
          @click="retryTranslation"
        >
          {{ $t('lyrics.translateRetry') }}
        </button>
      </div>

      <!-- Lyrics column -->
      <div class="lyrics-column">
        <div
          v-if="!noLyric"
          ref="lyricsContainer"
          class="lyrics-container"
          :class="{ unsynced: isUnsynced }"
          :style="lyricFontSize"
        >
          <div id="line-1" class="line line-spacer"></div>
          <div
            v-for="(line, index) in lyricToShow"
            :id="`line${index}`"
            :key="index"
            class="line"
            :class="{
              highlight:
                highlightLyricIndex >= 0 &&
                lyricToShow[highlightLyricIndex] &&
                line.time === lyricToShow[highlightLyricIndex].time,
              passed:
                highlightLyricIndex >= 0 &&
                lyricToShow[highlightLyricIndex] &&
                line.time >= 0 &&
                line.time < lyricToShow[highlightLyricIndex].time,
            }"
            @click="clickLyricLine(line.time)"
            @dblclick="clickLyricLine(line.time, true)"
          >
            <div class="content">
              <span
                v-if="$store.state.settings.showLyricsTime && line.time >= 0"
                class="line-time mono-stamp"
                >{{ formatTrackTime(line.time) }}</span
              >
              <span
                v-if="line.contents[0]"
                @click.right="openLyricMenu($event, line, 0)"
                >{{ line.contents[0] }}</span
              >
              <span
                v-if="
                  line.contents[1] &&
                  $store.state.settings.showLyricsTranslation
                "
                class="translation"
                @click.right="openLyricMenu($event, line, 1)"
                >{{ line.contents[1] }}</span
              >
            </div>
          </div>
          <ContextMenu v-if="!noLyric" ref="lyricMenu">
            <div class="item" @click="copyLyric(false)">{{
              $t('contextMenu.copyLyric')
            }}</div>
            <div
              v-if="
                rightClickLyric &&
                rightClickLyric.contents[1] &&
                $store.state.settings.showLyricsTranslation
              "
              class="item"
              @click="copyLyric(true)"
              >{{ $t('contextMenu.copyLyricWithTranslation') }}</div
            >
          </ContextMenu>
        </div>
        <div v-else class="lyrics-empty">
          <span class="region-label region-label--lone">No lyrics</span>
          <p class="empty-prompt">{{ $t('lyrics.empty') }}</p>
        </div>
      </div>

      <!-- Mobile bottom transport deck (shown on <= 640px where Player bar is covered) -->
      <footer class="lyrics-mobile-deck" @click.stop>
        <div class="mobile-seek">
          <span class="mono-stamp">{{
            formatTrackTime(player.progress) || '0:00'
          }}</span>
          <div class="mobile-slider">
            <vue-slider
              v-model="player.progress"
              :min="0"
              :max="player.currentTrackDuration"
              :interval="1"
              :drag-on-click="true"
              :duration="0"
              :dot-size="12"
              :height="3"
              tooltip="none"
              :lazy="true"
              :silent="true"
            />
          </div>
          <span class="mono-stamp">{{
            formatTrackTime(player.currentTrackDuration) || '0:00'
          }}</span>
        </div>
        <div class="mobile-controls">
          <button
            class="deck-btn"
            :class="{ active: player.shuffle }"
            :title="$t('player.shuffle')"
            @click="player.switchShuffle()"
          >
            <svg-icon icon-class="shuffle" />
          </button>
          <button
            class="deck-btn"
            :title="$t('player.previous')"
            @click="player.playPrevTrack()"
          >
            <svg-icon icon-class="previous" />
          </button>
          <button
            class="deck-btn deck-play"
            :title="$t(player.playing ? 'player.pause' : 'player.play')"
            @click="player.playOrPause()"
          >
            <svg-icon :icon-class="player.playing ? 'pause' : 'play'" />
          </button>
          <button
            class="deck-btn"
            :title="$t('player.next')"
            @click="player.playNextTrack()"
          >
            <svg-icon icon-class="next" />
          </button>
          <button
            class="deck-btn"
            :class="{ active: player.repeatMode !== 'off' }"
            :title="
              player.repeatMode === 'one'
                ? $t('player.repeatTrack')
                : $t('player.repeat')
            "
            @click="player.switchRepeatMode()"
          >
            <svg-icon
              v-show="player.repeatMode !== 'one'"
              icon-class="repeat"
            />
            <svg-icon
              v-show="player.repeatMode === 'one'"
              icon-class="repeat-1"
            />
          </button>
        </div>
      </footer>

      <!-- Lyric type switch (translation / pronunciation) -->
      <button
        v-show="
          isShowLyricTypeSwitch && $store.state.settings.showLyricsTranslation
        "
        class="lyric-type-toggle mono-stamp"
        :title="
          lyricType === 'translation'
            ? $t('player.translationLyric')
            : $t('player.PronunciationLyric')
        "
        @click="switchLyricType"
      >
        {{ lyricType === 'translation' ? '译' : '音' }}
      </button>
  </div>
</template>

<script>
import { mapState, mapMutations, mapActions } from 'vuex';
import VueSlider from 'vue-3-slider-component';
import '@/assets/css/slider.css';
import ContextMenu from '@/components/ContextMenu.vue';
import { formatTrackTime } from '@/utils/common';
import { resizeImage, handleCoverError } from '@/utils/filters';
import { getLyric, translateLyric } from '@/api/track';
import { lyricParser, copyLyric } from '@/utils/lyrics';
import {
  hasListSource,
  getListSourcePath,
  isNavigableAlbumId,
  isNavigableArtistId,
} from '@/utils/playList';

export default {
  name: 'Lyrics',
  components: {
    ContextMenu,
    VueSlider,
  },
  data() {
    return {
      lyricsInterval: null,
      lyric: [],
      tlyric: [],
      romalyric: [],
      lyricType: 'translation',
      highlightLyricIndex: -1,
      loadedLyricTrackId: 0,
      loadedLyricLang: '',
      plainKeepIndices: null,
      lyricRequestSeq: 0,
      translating: false,
      translationFailed: false,
      isFullscreen: !!document.fullscreenElement,
      rightClickLyric: null,
    };
  },
  computed: {
    ...mapState(['player', 'showLyrics']),
    currentTrack() {
      return this.player.currentTrack;
    },
    imageUrl() {
      return resizeImage(this.player.currentTrack?.al?.picUrl, 256);
    },
    showLyricsTranslation() {
      return this.$store.state.settings.showLyricsTranslation ?? true;
    },
    lyricTranslationLang() {
      return this.$store.state.settings.lyricTranslationLang || 'zh-CN';
    },
    isShowLyricTypeSwitch() {
      return this.romalyric.length > 0 && this.tlyric.length > 0;
    },
    lyricToShow() {
      const secondary =
        this.lyricType === 'translation' ? this.tlyric : this.romalyric;
      if (this.isUnsynced) {
        return this.lyric
          .map(({ time, content }, idx) => {
            if (!content) return null;
            const item = { time, content, contents: [content] };
            const extra = secondary[idx]?.content;
            if (extra && extra !== '//') item.contents.push(extra);
            return item;
          })
          .filter(Boolean);
      }
      const secondaryByTime = new Map(
        secondary
          .filter(item => Boolean(item.rawTime))
          .map(item => [item.rawTime, item.content])
      );
      return this.lyric
        .filter(({ content }) => Boolean(content))
        .map(({ time, content, rawTime }) => {
          const item = { time, content, contents: [content] };
          const extra = rawTime ? secondaryByTime.get(rawTime) : null;
          if (extra) item.contents.push(extra);
          return item;
        });
    },
    isUnsynced() {
      return this.lyric.length > 0 && this.lyric.every(l => l.time < 0);
    },
    lyricFontSize() {
      return {
        fontSize: `${this.$store.state.settings.lyricFontSize || 28}px`,
      };
    },
    noLyric() {
      return this.lyric.length == 0;
    },
    artist() {
      return this.currentTrack?.ar
        ? this.currentTrack.ar[0]
        : { id: 0, name: 'unknown' };
    },
    album() {
      return this.currentTrack?.al || { id: 0, name: 'unknown' };
    },
  },
  watch: {
    currentTrack() {
      this.highlightLyricIndex = -1;
      if (this.$refs.lyricsContainer) {
        this.$refs.lyricsContainer.scrollTop = 0;
      }
      this.getLyric();
    },
    showLyrics(show) {
      if (show) {
        const expectedLang = this.showLyricsTranslation
          ? this.lyricTranslationLang
          : '';
        if (
          this.loadedLyricTrackId !== this.currentTrack?.id ||
          (this.showLyricsTranslation && this.loadedLyricLang !== expectedLang)
        ) {
          this.getLyric({
            preserveScroll: this.loadedLyricTrackId === this.currentTrack?.id,
          });
        }
        this.setLyricsInterval();
        this.$store.commit('enableScrolling', false);
      } else {
        clearInterval(this.lyricsInterval);
        this.$store.commit('enableScrolling', true);
      }
    },
    showLyricsTranslation(enabled) {
      if (!enabled) {
        this.translating = false;
        this.translationFailed = false;
        return;
      }
      if (
        this.showLyrics &&
        this.currentTrack?.id &&
        this.loadedLyricLang !== this.lyricTranslationLang
      ) {
        this.getLyric({ preserveScroll: true });
      }
    },
    lyricTranslationLang() {
      this.loadedLyricLang = '';
      if (
        this.showLyrics &&
        this.showLyricsTranslation &&
        this.currentTrack?.id
      ) {
        this.getLyric({ preserveScroll: true });
      }
    },
  },
  created() {
    this.getLyric();
    if (this.showLyrics) {
      this.setLyricsInterval();
    }
    document.addEventListener('keydown', this.onDocKeydown);
    document.addEventListener('fullscreenchange', this.onFullscreenChange);
  },
  unmounted() {
    clearInterval(this.lyricsInterval);
    document.removeEventListener('keydown', this.onDocKeydown);
    document.removeEventListener('fullscreenchange', this.onFullscreenChange);
  },
  methods: {
    ...mapMutations(['toggleLyrics', 'updateModal']),
    ...mapActions(['likeATrack']),
    formatTrackTime,
    handleCoverError,
    isNavigableAlbumId,
    isNavigableArtistId,
    onDocKeydown(e) {
      if (e.key !== 'F11' || !this.showLyrics) return;
      e.preventDefault();
      this.fullscreen();
    },
    onFullscreenChange() {
      this.isFullscreen = !!document.fullscreenElement;
    },
    fullscreen() {
      if (document.fullscreenElement) {
        document.exitFullscreen();
      } else {
        document.documentElement.requestFullscreen();
      }
    },
    addToPlaylist() {
      this.$store.dispatch('fetchLikedPlaylist');
      this.updateModal({
        modalName: 'addTrackToPlaylistModal',
        key: 'show',
        value: true,
      });
      this.updateModal({
        modalName: 'addTrackToPlaylistModal',
        key: 'selectedTrackID',
        value: this.currentTrack?.id,
      });
    },
    goToAlbum() {
      if (!isNavigableAlbumId(this.album.id)) return;
      this.toggleLyrics();
      this.$router.push({
        name: 'album',
        params: { id: String(this.album.id) },
      });
    },
    toggleTranslationSetting() {
      this.$store.commit('updateSettings', {
        key: 'showLyricsTranslation',
        value: !this.showLyricsTranslation,
      });
    },
    retryTranslation() {
      const trackId = this.currentTrack?.id;
      if (!trackId || !this.showLyricsTranslation) return;
      const seq = ++this.lyricRequestSeq;
      this.requestTranslation(trackId, this.lyricTranslationLang, seq);
    },
    requestTranslation(trackId, targetLang, seq) {
      this.translating = true;
      this.translationFailed = false;
      return translateLyric(trackId, targetLang)
        .then(trData => {
          if (
            seq !== this.lyricRequestSeq ||
            this.currentTrack?.id !== trackId ||
            !this.showLyricsTranslation ||
            this.lyricTranslationLang !== targetLang
          ) {
            return;
          }
          this.translating = false;
          if (trData?.translationError) {
            this.translationFailed = true;
            return;
          }
          this.loadedLyricLang = targetLang;
          let { tlyric } = lyricParser(trData);
          if (this.isUnsynced && Array.isArray(this.plainKeepIndices)) {
            tlyric = this.plainKeepIndices.map(
              i => tlyric[i] || { rawTime: '', time: -1, content: '' }
            );
          }
          this.tlyric = tlyric;
          if (tlyric.length > 0) {
            this.lyricType = 'translation';
          }
        })
        .catch(() => {
          if (seq === this.lyricRequestSeq && this.currentTrack?.id === trackId) {
            this.translating = false;
            this.translationFailed = true;
          }
        });
    },
    getLyric(options = {}) {
      const { preserveScroll = false } = options;
      const trackId = this.currentTrack?.id;
      if (!trackId) return;
      const seq = ++this.lyricRequestSeq;
      const targetLang = this.showLyricsTranslation
        ? this.lyricTranslationLang
        : '';
      this.translating = false;
      this.translationFailed = false;
      return getLyric(trackId, targetLang).then(data => {
        if (seq !== this.lyricRequestSeq || this.currentTrack?.id !== trackId) {
          return false;
        }
        this.loadedLyricTrackId = trackId;
        this.loadedLyricLang = data?.needsTranslation ? '' : targetLang;
        const resetScroll = () => {
          if (preserveScroll) return;
          this.$nextTick(() => {
            if (this.$refs.lyricsContainer) {
              this.$refs.lyricsContainer.scrollTop = 0;
            }
          });
        };
        if (!data?.lrc?.lyric) {
          this.lyric = [];
          this.tlyric = [];
          this.romalyric = [];
          this.plainKeepIndices = null;
          this.highlightLyricIndex = -1;
          resetScroll();
          return false;
        } else {
          let { lyric, tlyric, romalyric } = lyricParser(data);
          const isPlainRaw = lyric.length > 0 && lyric.every(l => l.time < 0);
          const keepIndices = [];
          lyric = lyric.filter((l, idx) => {
            const keep = !/^作(词|曲)\s*(:|：)\s*无$/.exec(l.content);
            if (keep) keepIndices.push(idx);
            return keep;
          });
          if (isPlainRaw && tlyric.length > 0) {
            tlyric = keepIndices.map(
              i => tlyric[i] || { rawTime: '', time: -1, content: '' }
            );
          }
          let includeAM =
            lyric.length <= 10 &&
            lyric.map(l => l.content).includes('纯音乐，请欣赏');
          if (includeAM) {
            let reg = /^作(词|曲)\s*(:|：)\s*/;
            let author = this.currentTrack?.ar?.[0]?.name;
            lyric = lyric.filter(l => {
              let regExpArr = l.content.match(reg);
              return (
                !regExpArr || l.content.replace(regExpArr[0], '') !== author
              );
            });
          }
          if (lyric.length === 1 && includeAM) {
            this.lyric = [];
            this.tlyric = [];
            this.romalyric = [];
            this.plainKeepIndices = null;
            this.highlightLyricIndex = -1;
            resetScroll();
            return false;
          } else {
            this.lyric = lyric;
            this.tlyric = tlyric;
            this.romalyric = romalyric;
            this.plainKeepIndices = isPlainRaw ? keepIndices : null;
            if (!preserveScroll) {
              this.highlightLyricIndex = -1;
            }
            if (tlyric.length * romalyric.length > 0) {
              this.lyricType = 'translation';
            } else {
              this.lyricType =
                lyric.length > 0 ? 'translation' : 'romaPronunciation';
            }
            const syncedLines = lyric
              .filter(l => l.time >= 0)
              .map(l => ({ time: l.time, content: l.content }));
            if (syncedLines.length > 0) {
              window.electronAPI?.send('mini:lyrics', {
                id: trackId,
                lines: syncedLines,
              });
            }
            resetScroll();
            if (data?.needsTranslation && targetLang && this.showLyrics) {
              this.requestTranslation(trackId, targetLang, seq);
            }
            return true;
          }
        }
      });
    },
    switchLyricType() {
      this.lyricType =
        this.lyricType === 'translation' ? 'romaPronunciation' : 'translation';
    },
    clickLyricLine(value, startPlay = false) {
      if (value < 0 || this.isUnsynced) return;
      let jumpFlag = false;
      this.lyric.filter(function (item) {
        if (item.content == '纯音乐，请欣赏') {
          jumpFlag = true;
        }
      });
      if (window.getSelection().toString().length === 0 && !jumpFlag) {
        this.player.seek(value);
      }
      if (startPlay === true) {
        this.player.play();
      }
    },
    openLyricMenu(e, lyric, idx) {
      this.rightClickLyric = { ...lyric, idx };
      this.$refs.lyricMenu.openMenu(e);
      e.preventDefault();
    },
    copyLyric(withTranslation) {
      if (this.rightClickLyric) {
        const idx = this.rightClickLyric.idx;
        if (!withTranslation) {
          copyLyric(this.rightClickLyric.contents[idx]);
        } else {
          copyLyric(this.rightClickLyric.contents.join(' '));
        }
      }
    },
    setLyricsInterval() {
      clearInterval(this.lyricsInterval);
      this.lyricsInterval = setInterval(() => {
        if (this.isUnsynced) {
          this.highlightLyricIndex = -1;
          return;
        }
        const list = this.lyricToShow;
        if (!list.length) {
          this.highlightLyricIndex = -1;
          return;
        }
        const progress = this.player.seek(null, false) ?? 0;
        let oldHighlightLyricIndex = this.highlightLyricIndex;
        this.highlightLyricIndex = list.findIndex((l, index) => {
          let nextIdx = index + 1;
          while (nextIdx < list.length && list[nextIdx].time === l.time) {
            nextIdx++;
          }
          const nextLyric = list[nextIdx];
          return (
            progress >= l.time && (nextLyric ? progress < nextLyric.time : true)
          );
        });
        if (oldHighlightLyricIndex !== this.highlightLyricIndex) {
          const el = document.getElementById(`line${this.highlightLyricIndex}`);
          if (el)
            el.scrollIntoView({
              behavior: 'smooth',
              block: 'center',
            });
        }
      }, 50);
    },
    hasList() {
      return hasListSource();
    },
    getListPath() {
      return getListSourcePath();
    },
  },
};
</script>

<style lang="scss" scoped>
.lyrics-page {
  position: fixed;
  top: 0;
  right: 0;
  left: 0;
  bottom: 0;
  z-index: 200;
  background: var(--housing-base);
  color: var(--ink-strong);
  display: grid;
  grid-template-rows: auto auto 1fr;
  /* Anti-Apple-Music: no backdrop blur, no color extraction, no aurora. */
}

/* ------------ TOP BAR ------------ */
.lyrics-top {
  display: grid;
  grid-template-columns: minmax(0, 1fr) auto auto;
  align-items: center;
  gap: 24px;
  padding: calc(18px + var(--safe-top)) calc(5vw + var(--safe-right)) 16px
    calc(5vw + var(--safe-left));
  border-bottom: 1px solid var(--housing-hairline);
  -webkit-app-region: drag;
}

.lyrics-id {
  display: flex;
  align-items: center;
  gap: 14px;
  min-width: 0;
  -webkit-app-region: no-drag;
}

.cover-thumb {
  width: 56px;
  height: 56px;
  border-radius: 4px;
  overflow: hidden;
  background: var(--housing-elev);
  padding: 0;
  flex-shrink: 0;
  cursor: pointer;

  img {
    width: 100%;
    height: 100%;
    object-fit: cover;
    transition: filter var(--motion-fast) var(--ease-out);
  }

  &:hover img {
    filter: brightness(1.08);
  }
}

.lyrics-meta {
  min-width: 0;
  display: flex;
  flex-direction: column;
  gap: 4px;
}

.lyrics-track {
  font-size: 1.0625rem;
  font-weight: 600;
  color: var(--ink-strong);
  white-space: nowrap;
  overflow: hidden;
  text-overflow: ellipsis;

  a {
    text-decoration: none;
    &:hover {
      text-decoration: underline;
    }
  }
}

.lyrics-sub {
  font-size: 0.875rem;
  color: var(--ink-mid);
  white-space: nowrap;
  overflow: hidden;
  text-overflow: ellipsis;

  .dot-sep {
    margin: 0 6px;
    opacity: 0.6;
  }

  a {
    text-decoration: none;
    &:hover {
      text-decoration: underline;
    }
  }
}

.lyrics-stamps {
  display: flex;
  gap: 6px;
  color: var(--ink-soft);
  letter-spacing: 0.06em;
  -webkit-app-region: no-drag;

  .time-sep {
    opacity: 0.5;
  }
}

.lyrics-actions {
  display: flex;
  gap: 4px;
  -webkit-app-region: no-drag;
}

.action-btn {
  width: 32px;
  height: 32px;
  border-radius: 6px;
  display: inline-flex;
  align-items: center;
  justify-content: center;
  color: var(--ink-soft);
  background: transparent;
  transition: background-color var(--motion-fast) var(--ease-out),
    color var(--motion-fast) var(--ease-out);

  :deep(.svg-icon) {
    width: 16px;
    height: 16px;
  }

  &:hover {
    background: var(--housing-elev);
    color: var(--ink-strong);
  }
}

.translate-toggle-btn {
  font-size: 12px;
  font-weight: 600;
  letter-spacing: 0;
  border: 1px solid transparent;

  &.active {
    color: var(--tape-orange);
    background: var(--tape-orange-soft);
    border-color: var(--housing-hairline);
  }

  &.loading {
    opacity: 0.72;
  }
}

/* ------------ REGION LABEL ------------ */
.lyrics-region {
  padding: 14px 5vw 0;
  display: flex;
  align-items: center;
  justify-content: center;
  gap: 10px;
}

.translation-status {
  font-size: 11px;
  letter-spacing: 0.06em;
  color: var(--ink-soft);
}

.translation-retry {
  padding: 2px 8px;
  border-radius: 4px;
  border: 1px solid var(--housing-hairline);
  background: var(--housing-elev);
  color: var(--ink-mid);
  cursor: pointer;
  transition: color var(--motion-fast) var(--ease-out),
    border-color var(--motion-fast) var(--ease-out);

  &:hover {
    color: var(--tape-orange);
    border-color: var(--tape-orange);
  }
}

/* ------------ LYRICS COLUMN ------------ */
.lyrics-column {
  display: flex;
  justify-content: center;
  overflow: hidden;
  padding: 8px 5vw calc(var(--shell-bottom) + 24px);
}

.lyrics-container {
  width: min(720px, 90%);
  height: 100%;
  overflow-y: auto;
  scrollbar-width: none;
  text-align: center;

  &::-webkit-scrollbar {
    display: none;
  }
}

.line {
  margin: 14px 0;
  padding: 12px 18px;
  border-radius: 8px;
  cursor: pointer;
  transition: background-color var(--motion-base) var(--ease-out);

  &:hover {
    background: var(--housing-elev);
  }

  .content {
    display: flex;
    flex-direction: column;
    gap: 6px;
    align-items: center;
    transition: transform var(--motion-base) var(--ease-out);

    span {
      color: var(--ink-strong);
      opacity: 0.32;
      font-weight: 500;
      line-height: 1.45;
      transition: opacity var(--motion-base) var(--ease-out),
        color var(--motion-base) var(--ease-out);
    }

    span.line-time {
      font-size: 11px;
      letter-spacing: 0.08em;
      color: var(--ink-soft);
      opacity: 0.55;
    }

    span.translation {
      font-size: 0.7em;
      opacity: 0.22;
    }
  }

  &.passed .content span {
    opacity: 0.18;
  }

  &.highlight {
    background: transparent;

    .content {
      transform: scale(1.04);
    }

    .content span {
      opacity: 1;
      color: var(--tape-orange);
    }

    .content span.translation {
      opacity: 0.7;
      color: var(--tape-orange);
    }
  }
}

.line.line-spacer {
  margin-top: 30vh;
  pointer-events: none;
  background: transparent !important;
  opacity: 0;
}

.lyrics-container > .line:last-child {
  margin-bottom: calc(40vh);
}

.lyrics-container.unsynced {
  .line {
    cursor: default;

    &:hover {
      background: transparent;
    }

    .content span {
      opacity: 0.82;
    }

    .content span.translation {
      opacity: 0.56;
    }
  }

  .line.line-spacer {
    margin-top: 8vh;
  }
}

/* ------------ EMPTY STATE ------------ */
.lyrics-empty {
  width: min(720px, 90%);
  display: flex;
  flex-direction: column;
  align-items: center;
  gap: 16px;
  padding-top: 18vh;
  align-self: center;
  text-align: center;

  .empty-prompt {
    font-size: 0.9375rem;
    color: var(--ink-soft);
  }
}

/* ------------ LYRIC TYPE SWITCH ------------ */
.lyric-type-toggle {
  position: fixed;
  right: 24px;
  bottom: calc(var(--shell-bottom) + 16px);
  z-index: 210;
  width: 32px;
  height: 32px;
  border-radius: 6px;
  background: var(--housing-elev);
  color: var(--ink-mid);
  font-size: 13px;
  letter-spacing: 0;
  display: inline-flex;
  align-items: center;
  justify-content: center;
  transition: color var(--motion-fast) var(--ease-out),
    background-color var(--motion-fast) var(--ease-out);

  &:hover {
    color: var(--tape-orange);
    background: var(--tape-orange-soft);
  }
}

/* ------------ MOBILE DECK ------------ */
.lyrics-mobile-deck {
  display: none;
}

@media (max-width: 640px) {
  .lyrics-page {
    grid-template-rows: auto auto 1fr auto;
  }

  .lyrics-top {
    grid-template-columns: minmax(0, 1fr) auto;
    gap: 10px;
    padding: calc(10px + var(--safe-top)) calc(14px + var(--safe-right)) 10px
      calc(14px + var(--safe-left));
  }

  .cover-thumb {
    width: 44px;
    height: 44px;
  }

  .lyrics-id {
    gap: 10px;
  }

  .lyrics-track {
    font-size: 0.9375rem;
  }

  .lyrics-sub {
    font-size: 0.8125rem;
  }

  .lyrics-stamps,
  .fullscreen-btn {
    display: none;
  }

  .action-btn {
    width: 36px;
    height: 36px;
  }

  .lyrics-region {
    padding: 10px 14px 0;
  }

  .lyrics-column {
    padding: 4px 14px 8px;
  }

  .lyrics-container {
    width: 100%;
    font-size: clamp(18px, 5vw, 22px) !important;
  }

  .line {
    margin: 8px 0;
    padding: 10px 12px;
  }

  .lyric-type-toggle {
    right: calc(16px + var(--safe-right));
    bottom: calc(122px + var(--safe-bottom));
  }

  .lyrics-mobile-deck {
    display: flex;
    flex-direction: column;
    gap: 10px;
    padding: 12px calc(18px + var(--safe-right))
      calc(14px + var(--safe-bottom)) calc(18px + var(--safe-left));
    background: var(--housing-base);
    border-top: 1px solid var(--housing-hairline);
  }

  .mobile-seek {
    display: flex;
    align-items: center;
    gap: 10px;
    color: var(--ink-soft);
    font-size: 11px;

    .mono-stamp {
      min-width: 34px;
      text-align: center;
    }
  }

  .mobile-slider {
    flex: 1;
    min-width: 0;

    :deep(.vue-slider) {
      width: 100% !important;
      padding: 6px 0 !important;
    }

    :deep(.vue-slider-rail) {
      background: var(--housing-divider) !important;
      border-radius: 999px !important;
    }

    :deep(.vue-slider-process) {
      background: var(--tape-orange) !important;
      border-radius: 999px !important;
    }

    :deep(.vue-slider-dot-handle) {
      background: var(--ink-strong) !important;
      border: none !important;
      box-shadow: none !important;
    }
  }

  .mobile-controls {
    display: flex;
    align-items: center;
    justify-content: space-between;
    max-width: 320px;
    width: 100%;
    margin: 0 auto;
  }

  .deck-btn {
    width: 40px;
    height: 40px;
    border-radius: 8px;
    display: inline-flex;
    align-items: center;
    justify-content: center;
    background: transparent;
    color: var(--ink-mid);
    transition: color var(--motion-fast) var(--ease-out),
      background-color var(--motion-fast) var(--ease-out),
      transform var(--motion-fast) var(--ease-out);

    :deep(.svg-icon) {
      width: 18px;
      height: 18px;
    }

    &:active {
      transform: scale(0.94);
    }

    &.active {
      color: var(--tape-orange);
      background: var(--tape-orange-soft);
    }
  }

  .deck-play {
    width: 48px;
    height: 48px;
    border-radius: 999px;
    background: var(--tape-orange);
    color: var(--tape-orange-ink);

    :deep(.svg-icon) {
      width: 20px;
      height: 20px;
    }
  }
}

/* ------------ TRANSITION ------------ */
.slide-up-enter-active,
.slide-up-leave-active {
  transition: transform var(--motion-slow) var(--ease-out);
}

.slide-up-enter-from,
.slide-up-leave-to {
  transform: translateY(100%);
}
</style>
