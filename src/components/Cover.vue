<template>
  <div
    class="cover"
    :class="{ 'cover-hover': coverHover, 'is-focused': focus && coverHover }"
    @mouseover="focus = true"
    @mouseleave="focus = false"
    @click="clickCoverToPlay ? play() : goTo()"
  >
    <div class="cover-container" :style="imageStyles">
      <img
        :src="computedImageUrl"
        loading="lazy"
        @error="handleCoverError"
      />
      <div class="shade">
        <button
          v-show="focus"
          class="play-button"
          :style="playButtonStyles"
          @click.stop="play()"
          ><svg-icon icon-class="play" />
        </button>
      </div>
    </div>
  </div>
</template>

<script>
import { resizeImage, handleCoverError } from '@/utils/filters';

export default {
  props: {
    id: { type: [Number, String], required: true },
    type: { type: String, required: true },
    imageUrl: { type: String, default: '' },
    fixedSize: { type: Number, default: 0 },
    playButtonSize: { type: Number, default: 22 },
    coverHover: { type: Boolean, default: true },
    alwaysShowPlayButton: { type: Boolean, default: true },
    alwaysShowShadow: { type: Boolean, default: false },
    clickCoverToPlay: { type: Boolean, default: false },
    shadowMargin: { type: Number, default: 12 },
    radius: { type: Number, default: 8 },
  },
  data() {
    return {
      focus: false,
    };
  },
  computed: {
    computedImageUrl() {
      return resizeImage(this.imageUrl, 512);
    },
    imageStyles() {
      let styles = {};
      if (this.fixedSize !== 0) {
        styles.width = this.fixedSize + 'px';
        styles.height = this.fixedSize + 'px';
      }
      return styles;
    },
    playButtonStyles() {
      let styles = {};
      styles.width = this.playButtonSize + '%';
      styles.height = this.playButtonSize + '%';
      return styles;
    },
  },
  methods: {
    handleCoverError,
    play() {
      const player = this.$store.state.player;
      const playActions = {
        album: player.playAlbumByID,
        playlist: player.playPlaylistByID,
        artist: player.playArtistByID,
      };
      if (playActions[this.type]) {
        playActions[this.type].bind(player)(this.id);
      }
    },
    goTo() {
      this.$router.push({ name: this.type, params: { id: String(this.id) } });
    },
  },
};
</script>

<style lang="scss" scoped>
.cover {
  position: relative;
}
.cover-container {
  position: relative;
  width: 100%;
  aspect-ratio: 1 / 1;
  border-radius: 6px;
  border: 1px solid var(--housing-hairline);
  background: var(--housing-elev);
  box-sizing: border-box;
  overflow: hidden;
}

img {
  display: block;
  width: 100%;
  height: 100%;
  user-select: none;
  object-fit: cover;
  transition: filter var(--motion-fast) var(--ease-out);
}

.cover-hover {
  &:hover {
    cursor: pointer;
  }
}

.cover-hover.is-focused img {
  filter: brightness(0.82);
}

.shade {
  position: absolute;
  inset: 0;
  display: flex;
  justify-content: center;
  align-items: center;
  pointer-events: none;
}

.play-button {
  pointer-events: auto;
  display: flex;
  justify-content: center;
  align-items: center;
  color: var(--tape-orange-ink);
  background: var(--tape-orange);
  border: none;
  height: 22%;
  width: 22%;
  border-radius: 50%;
  cursor: pointer;
  transition: background var(--motion-fast) var(--ease-out),
    transform var(--motion-fast) var(--ease-out);

  .svg-icon {
    width: 44%;
    margin-left: 3px;
  }

  &:hover {
    background: var(--tape-orange-bright);
  }
  &:active {
    transform: scale(0.94);
  }
}
</style>
