<template>
  <div
    class="track"
    :class="trackClass"
    :style="trackStyle"
    :title="showUnavailableSongInGreyStyle ? track.reason : ''"
    @mouseover="hover = true"
    @mouseleave="hover = false"
  >
    <img
      v-if="!isAlbum"
      :src="imgUrl"
      loading="lazy"
      decoding="async"
      :class="{ hover: focus }"
      @click.stop="playTrack"
      @error="handleCoverError"
    />
    <div v-if="showOrderNumber" class="no">
      <button v-show="focus && playable && !isPlaying" @click.stop="playTrack">
        <svg-icon
          icon-class="play"
          style="height: 14px; width: 14px"
        ></svg-icon>
      </button>
      <span v-show="(!focus || !playable) && !isPlaying">{{ trackNo }}</span>
      <button v-show="isPlaying" @click.stop="playTrack">
        <svg-icon
          icon-class="volume"
          style="height: 16px; width: 16px"
        ></svg-icon>
      </button>
    </div>
    <div class="title-and-artist">
      <div class="container">
        <div class="title">
          {{ track.name }}
          <span v-if="isSubTitle" :title="subTitle" class="sub-title">
            ({{ subTitle }})
          </span>
          <span v-if="isLocalTrack" class="local-badge mono-stamp">LOCAL</span>
          <span v-if="isAlbum" class="featured">
            <ArtistsInLine
              :artists="track.ar"
              :exclude="albumObject.artist.name"
              prefix="-"
          /></span>
          <span
            v-if="isAlbum && (track.mark & 1048576) === 1048576"
            class="explicit-symbol"
            ><ExplicitSymbol
          /></span>
        </div>
        <div v-if="!isAlbum" class="artist">
          <span
            v-if="(track.mark & 1048576) === 1048576"
            class="explicit-symbol before-artist"
            ><ExplicitSymbol :size="15"
          /></span>
          <ArtistsInLine :artists="artists" />
        </div>
      </div>
      <div></div>
    </div>

    <div v-if="showAlbumName" class="album">
      <router-link
        v-if="hasLinkableAlbum"
        :to="{ name: 'album', params: { id: String(album.id) } }"
        @click.stop
      >{{ album.name }}</router-link>
      <span v-else-if="album && album.name" class="album-plain">{{ album.name }}</span>
      <div></div>
    </div>

    <div
      v-if="type !== 'cloudDisk'"
      class="actions"
      :class="{ 'mobile-only-actions': !showLikeButton }"
    >
      <button
        class="like-btn"
        :class="{ 'is-liked': isLiked, 'is-visible': focus || isLiked }"
        @click.stop="likeThisSong"
      >
        <svg-icon v-show="!isLiked" icon-class="heart"></svg-icon>
        <svg-icon v-show="isLiked" icon-class="heart-solid"></svg-icon>
      </button>
      <button
        class="more-btn"
        :class="{ 'is-visible': focus }"
        :aria-label="$t('contextMenu.addToPlaylist')"
        @click.stop="openTrackMenu"
      >
        <svg-icon icon-class="more"></svg-icon>
      </button>
    </div>
    <div v-if="showTrackTime" class="time">
      {{ formatTime(track.dt) }}
    </div>

    <div v-if="track.playCount" class="count"> {{ track.playCount }}</div>
  </div>
</template>

<script>
import ArtistsInLine from '@/components/ArtistsInLine.vue';
import ExplicitSymbol from '@/components/ExplicitSymbol.vue';
import { mapGetters } from 'vuex';
import { formatTime, resizeImage, handleCoverError } from '@/utils/filters';
import { isNavigableAlbumId } from '@/utils/playList';
import { isNil } from 'lodash';

export default {
  name: 'TrackListItem',
  components: { ArtistsInLine, ExplicitSymbol },

  props: {
    trackProp: Object,
    trackNo: Number,
    columnNumber: {
      type: Number,
      default: 1,
    },
    highlightPlayingTrack: {
      type: Boolean,
      default: true,
    },
    // 由 TrackList 统一算好传下来，避免每一行都去订阅 player.currentTrack
    isPlaying: {
      type: Boolean,
      default: false,
    },
    selected: {
      type: Boolean,
      default: false,
    },
    type: {
      type: String,
      default: 'tracklist',
    },
    albumObject: {
      type: Object,
      default: () => ({
        artist: { name: '' },
      }),
    },
    rightClickedTrackId: {
      type: [Number, String],
      default: 0,
    },
  },

  data() {
    return { hover: false, trackStyle: {} };
  },

  computed: {
    ...mapGetters(['likedSongIdSet']),
    track() {
      return this.type === 'cloudDisk'
        ? this.trackProp.simpleSong
        : this.trackProp;
    },
    playable() {
      return this.track?.privilege?.pl > 0 || this.track?.playable;
    },
    isLocalTrack() {
      return (
        this.track?.storageTier === 'local' ||
        this.track?.sourceType === 'local' ||
        String(this.track?.rawId || '').startsWith('local:')
      );
    },
    imgUrl() {
      let image =
        this.track?.al?.picUrl ??
        this.track?.album?.picUrl ??
        '/img/cover-blank.svg';
      return resizeImage(image, 96);
    },
    artists() {
      const { ar, artists } = this.track;
      if (!isNil(ar)) return ar;
      if (!isNil(artists)) return artists;
      return [];
    },
    album() {
      return this.track.album || this.track.al || this.track?.simpleSong?.al;
    },
    subTitle() {
      let tn = undefined;
      if (
        this.track?.tns?.length > 0 &&
        this.track.name !== this.track.tns[0]
      ) {
        tn = this.track.tns[0];
      }

      //优先显示alia
      if (this.$store.state.settings.subTitleDefault) {
        return this.track?.alia?.length > 0 ? this.track.alia[0] : tn;
      } else {
        return tn === undefined ? this.track.alia[0] : tn;
      }
    },
    isAlbum() {
      return this.type === 'album';
    },
    isSubTitle() {
      return (
        (this.track?.tns?.length > 0 &&
          this.track.name !== this.track.tns[0]) ||
        this.track.alia?.length > 0
      );
    },
    isPlaylist() {
      return this.type === 'playlist';
    },
    isLiked() {
      return this.likedSongIdSet.has(this.track?.id);
    },
    trackClass() {
      let trackClass = [this.type];
      if (!this.playable && this.showUnavailableSongInGreyStyle)
        trackClass.push('disable');
      if (this.isPlaying && this.highlightPlayingTrack)
        trackClass.push('playing');
      if (this.selected) trackClass.push('selected');
      if (this.focus) trackClass.push('focus');
      return trackClass;
    },
    isMenuOpened() {
      return this.rightClickedTrackId === this.track.id ? true : false;
    },
    focus() {
      return (
        (this.hover && this.rightClickedTrackId === 0) || this.isMenuOpened
      );
    },
    showUnavailableSongInGreyStyle() {
      return false;
    },
    hasLinkableAlbum() {
      return isNavigableAlbumId(this.album?.id);
    },
    showLikeButton() {
      return (
        (this.type !== 'tracklist' || this.columnNumber === 1) &&
        this.type !== 'cloudDisk'
      );
    },
    showOrderNumber() {
      return this.type === 'album';
    },
    showAlbumName() {
      return (
        this.type !== 'album' &&
        (this.type !== 'tracklist' || this.columnNumber === 1)
      );
    },
    showTrackTime() {
      return this.type !== 'tracklist' || this.columnNumber === 1;
    },
  },

  methods: {
    formatTime,
    handleCoverError,
    goToAlbum() {
      if (!this.hasLinkableAlbum) return;
      this.$router.push({
        name: 'album',
        params: { id: String(this.album.id) },
      });
    },
    playTrack() {
      this.$emit('play-this-list', this.track.id);
    },
    likeThisSong() {
      this.$emit('like-a-track', this.track.id);
    },
    openTrackMenu(e) {
      this.$emit('open-menu', e);
    },
  },
};
</script>

<style lang="scss" scoped>
button {
  display: flex;
  justify-content: center;
  align-items: center;
  padding: 8px;
  background: transparent;
  border-radius: 8px;
  transition: background-color var(--motion-fast) var(--ease-out),
    color var(--motion-fast) var(--ease-out),
    transform var(--motion-fast) var(--ease-out);
  .svg-icon {
    height: 16px;
    width: 16px;
    color: var(--ink-soft);
  }
  &:hover {
    background-color: var(--housing-divider);
    .svg-icon {
      color: var(--ink-strong);
    }
  }
  &:active {
    transform: scale(0.96);
  }
}

.track {
  display: flex;
  align-items: center;
  min-width: 0;
  padding: 10px 12px;
  border-radius: 8px;
  user-select: none;

  .no {
    display: flex;
    justify-content: center;
    align-items: center;
    border-radius: 8px;
    margin: 0 20px 0 10px;
    width: 12px;
    color: var(--color-text);
    cursor: default;
    span {
      opacity: 0.58;
    }
  }

  .explicit-symbol {
    opacity: 0.28;
    color: var(--color-text);
    .svg-icon {
      margin-bottom: -3px;
    }
  }

  .explicit-symbol.before-artist {
    .svg-icon {
      margin-bottom: -3px;
    }
  }

  img {
    border-radius: 6px;
    height: 44px;
    width: 44px;
    flex-shrink: 0;
    margin-right: 18px;
    border: 1px solid var(--housing-hairline);
    background: var(--housing-elev);
    box-sizing: border-box;
    object-fit: cover;
    cursor: pointer;
  }

  .title-and-artist {
    flex: 1;
    min-width: 0;
    display: flex;
    .container {
      display: flex;
      flex-direction: column;
      min-width: 0;
      width: 100%;
    }
    .title {
      font-size: 18px;
      font-weight: 600;
      color: var(--color-text);
      cursor: default;
      padding-right: 16px;
      white-space: nowrap;
      overflow: hidden;
      text-overflow: ellipsis;
      .featured {
        margin-right: 2px;
        font-weight: 500;
        font-size: 14px;
        opacity: 0.72;
      }
      .sub-title {
        color: #7a7a7a;
        opacity: 0.7;
        margin-left: 4px;
      }
      .local-badge {
        font-family: var(--font-mono);
        font-size: 10px;
        color: var(--ink-soft);
        background: var(--housing-elev);
        border: 1px solid var(--housing-hairline);
        padding: 1px 4px;
        border-radius: 3px;
        margin-left: 6px;
        letter-spacing: 0.04em;
        vertical-align: middle;
        line-height: 1;
      }
    }
    .artist {
      margin-top: 2px;
      font-size: 13px;
      opacity: 0.68;
      color: var(--color-text);
      padding-right: 16px;
      white-space: nowrap;
      overflow: hidden;
      text-overflow: ellipsis;
      a {
        span {
          margin-right: 3px;
          opacity: 0.8;
        }
        &:hover {
          text-decoration: underline;
          cursor: pointer;
        }
      }
    }
  }
  .album {
    flex: 1;
    min-width: 0;
    padding-right: 16px;
    font-size: 16px;
    opacity: 0.88;
    color: var(--color-text);
    display: -webkit-box;
    -webkit-box-orient: vertical;
    -webkit-line-clamp: 2;
    overflow: hidden;
    overflow-wrap: break-word;
    word-break: normal;
  }
  .time,
  .count {
    font-family: var(--font-mono);
    font-size: 13px;
    letter-spacing: 0.04em;
    width: 50px;
    cursor: default;
    display: flex;
    justify-content: flex-end;
    margin-right: 10px;
    font-variant-numeric: tabular-nums;
    color: var(--ink-soft);
  }
  .count {
    font-weight: 500;
    font-size: 14px;
    line-height: 18px;
    color: var(--ink-mid);
  }
}

.track.selected {
  background: var(--color-primary-bg);
}

.track.focus {
  transition: background-color var(--motion-fast) var(--ease-out);
  background: var(--color-secondary-bg);
}

.track.disable {
  img {
    filter: grayscale(1) opacity(0.6);
  }
  .title,
  .artist,
  .album,
  .time,
  .no,
  .featured {
    opacity: 0.28 !important;
  }
  &:hover {
    background: none;
  }
}

.track.tracklist {
  img {
    height: 36px;
    width: 36px;
    border-radius: 6px;
    margin-right: 14px;
    cursor: pointer;
  }
  .title {
    font-size: 16px;
  }
  .artist {
    font-size: 12px;
  }
}

.track.album {
  min-height: 40px;
}

.actions {
  width: 76px;
  display: flex;
  align-items: center;
  justify-content: flex-end;
  gap: 2px;
  flex-shrink: 0;

  &.mobile-only-actions {
    display: none;
  }

  .like-btn,
  .more-btn {
    opacity: 0;
    pointer-events: none;
    transition: opacity var(--motion-fast) var(--ease-out),
      background-color var(--motion-fast) var(--ease-out);

    &.is-visible {
      opacity: 1;
      pointer-events: auto;
    }
  }

  .like-btn.is-liked .svg-icon {
    color: var(--tape-orange);
  }
}

@media (max-width: 768px), (hover: none) and (pointer: coarse) {
  .actions {
    width: auto;

    &.mobile-only-actions {
      display: flex;
    }

    .like-btn,
    .more-btn {
      opacity: 0.78;
      pointer-events: auto;
    }

    .like-btn.is-liked {
      opacity: 1;
    }
  }
}

@media (max-width: 640px) {
  .track {
    padding: 8px 6px;

    .no {
      margin: 0 12px 0 4px;
    }

    img {
      width: 40px;
      height: 40px;
      margin-right: 12px;
    }

    .title-and-artist {
      .title {
        font-size: 15px;
        padding-right: 8px;
      }

      .artist {
        font-size: 12px;
        padding-right: 8px;
      }
    }

    .album,
    .time {
      display: none;
    }

    .count {
      width: auto;
      margin-right: 4px;
      margin-left: 6px;
      font-size: 12px;
    }
  }

  .track.tracklist {
    img {
      width: 40px;
      height: 40px;
      margin-right: 12px;
    }

    .title-and-artist .title {
      font-size: 15px;
    }
  }

  button {
    padding: 7px;
  }
}

.track.playing {
  background: var(--color-primary-bg);
  color: var(--color-primary);
  .title,
  .album,
  .time,
  .title-and-artist .sub-title {
    color: var(--color-primary);
  }
  .title .featured,
  .artist,
  .explicit-symbol,
  .count {
    color: var(--color-primary);
    opacity: 0.88;
  }
  .no span {
    color: var(--color-primary);
    opacity: 0.78;
  }
}
</style>
