<template>
  <div class="cover-row" :style="rowStyles">
    <div
      v-for="item in items"
      :key="String(item.id)"
      class="item"
      :class="{ artist: type === 'artist' }"
    >
      <Cover
        :id="item.id"
        :image-url="getImageUrl(item)"
        :type="type"
        :play-button-size="type === 'artist' ? 26 : playButtonSize"
      />
      <div class="text">
        <div v-if="showPlayCount" class="info">
          <span class="play-count"
            ><svg-icon icon-class="play" />{{ formatPlayCount(item.playCount) }}
          </span>
        </div>
        <div class="title" :style="{ fontSize: subTextFontSize }">
          <span v-if="isExplicit(item)" class="explicit-symbol"
            ><ExplicitSymbol
          /></span>
          <span v-if="isPrivacy(item)" class="lock-icon">
            <svg-icon icon-class="lock"
          /></span>
          <router-link :to="getTitleLink(item)">{{ item.name }}</router-link>
        </div>
        <div v-if="type !== 'artist' && subText !== 'none'" class="info">
          <template v-if="subText === 'artist' && getArtistObj(item)">
            <router-link
              v-if="isNavigableArtistId(getArtistObj(item).id)"
              :to="{
                name: 'artist',
                params: { id: String(getArtistObj(item).id) },
              }"
              >{{ getArtistObj(item).name }}</router-link
            >
            <span v-else>{{ getArtistObj(item).name }}</span>
          </template>
          <span v-else>{{ getSubText(item) }}</span>
        </div>
      </div>
    </div>
  </div>
</template>

<script>
import Cover from '@/components/Cover.vue';
import ExplicitSymbol from '@/components/ExplicitSymbol.vue';
import { formatPlayCount, resizeImage } from '@/utils/filters';
import { isNavigableArtistId } from '@/utils/playList';

export default {
  name: 'CoverRow',
  components: {
    Cover,
    ExplicitSymbol,
  },
  props: {
    items: { type: Array, required: true },
    type: { type: String, required: true },
    subText: { type: String, default: 'none' },
    subTextFontSize: { type: String, default: '16px' },
    showPlayCount: { type: Boolean, default: false },
    columnNumber: { type: Number, default: 5 },
    gap: { type: String, default: '44px 24px' },
    playButtonSize: { type: Number, default: 22 },
  },
  computed: {
    rowStyles() {
      return {
        '--cover-cols': this.columnNumber,
        '--cover-gap': this.gap,
      };
    },
  },
  methods: {
    formatPlayCount,
    isNavigableArtistId,
    getArtistObj(item) {
      return item.artist || (item.artists && item.artists[0]) || null;
    },
    getSubText(item) {
      if (this.subText === 'copywriter') return item.copywriter;
      if (this.subText === 'description') return item.description;
      if (this.subText === 'updateFrequency') return item.updateFrequency;
      if (this.subText === 'creator') return item.creator?.nickname || '';
      if (this.subText === 'releaseYear')
        return item.releaseYear || (item.publishTime ? new Date(item.publishTime).getFullYear() : '');
      if (this.subText === 'albumType+releaseYear') {
        let albumType = item.type || 'Album';
        if (item.type === 'EP/Single') {
          albumType = item.size === 1 ? 'Single' : 'EP';
        } else if (item.type === 'Single') {
          albumType = 'Single';
        } else if (item.type === '专辑') {
          albumType = 'Album';
        }
        const year = item.releaseYear || (item.publishTime ? new Date(item.publishTime).getFullYear() : '');
        return year ? `${albumType} · ${year}` : albumType;
      }
      return '';
    },
    isPrivacy(item) {
      return this.type === 'playlist' && item.privacy === 10;
    },
    isExplicit(item) {
      return this.type === 'album' && typeof item.mark === 'number' && (item.mark & 1048576) === 1048576;
    },
    getTitleLink(item) {
      return { name: this.type, params: { id: String(item.id) } };
    },
    getImageUrl(item) {
      let img = item.img1v1Url || item.picUrl || item.coverImgUrl;
      return resizeImage(img, 256);
    },
  },
};
</script>

<style lang="scss" scoped>
.cover-row {
  display: grid;
  width: 100%;
  grid-template-columns: repeat(var(--cover-cols, 5), minmax(0, 1fr));
  gap: var(--cover-gap, 44px 24px);
}

@media (max-width: 900px) {
  .cover-row {
    grid-template-columns: repeat(min(var(--cover-cols, 5), 3), minmax(0, 1fr));
    gap: 24px 16px;
  }
}

@media (max-width: 640px) {
  .cover-row {
    grid-template-columns: repeat(2, minmax(0, 1fr));
    gap: 18px 12px;
  }
}

.item {
  min-width: 0;
  color: var(--ink-strong);
  .text {
    margin-top: 8px;
    min-width: 0;
    .title {
      font-size: 15px;
      font-weight: 600;
      line-height: 20px;
      display: -webkit-box;
      -webkit-box-orient: vertical;
      -webkit-line-clamp: 2;
      overflow: hidden;
      overflow-wrap: break-word;
      word-break: normal;

      a {
        color: var(--ink-strong);
        text-decoration: none;
        &:hover {
          color: var(--tape-orange);
        }
      }
    }
    .info {
      font-size: 12px;
      color: var(--ink-soft);
      line-height: 18px;
      display: -webkit-box;
      -webkit-box-orient: vertical;
      -webkit-line-clamp: 2;
      overflow: hidden;
      overflow-wrap: break-word;
      word-break: normal;

      :deep(a) {
        color: var(--ink-soft);
        text-decoration: none;
        &:hover {
          color: var(--ink-mid);
        }
      }
    }
  }
}

.item.artist {
  display: flex;
  flex-direction: column;
  text-align: left;
  .title {
    margin-top: 6px;
  }
}

@media (max-width: 834px) {
  .item .text .title {
    font-size: 14px;
  }
}

.explicit-symbol {
  opacity: 0.28;
  color: var(--ink-soft);
  float: right;
  .svg-icon {
    margin-bottom: -3px;
  }
}

.lock-icon {
  opacity: 0.28;
  color: var(--ink-soft);
  margin-right: 4px;
  .svg-icon {
    height: 12px;
    width: 12px;
  }
}

.play-count {
  font-weight: 600;
  color: var(--ink-soft);
  font-size: 12px;
  .svg-icon {
    margin-right: 3px;
    height: 8px;
    width: 8px;
  }
}
</style>
