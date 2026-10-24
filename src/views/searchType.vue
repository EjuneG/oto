<template>
  <div v-show="show" class="search-type-page">
    <div class="masthead">
      <span class="view-tag mono-stamp">SEARCH / MORE RESULTS</span>
      <h1 class="page-title">
        <span class="type-label">{{ typeNameTable[type] || type }}</span>
        <span class="query-text">"{{ keywords }}"</span>
      </h1>
    </div>

    <!-- 艺人查看更多：硬件铭牌卡网格 -->
    <div v-if="type === 'artists'" class="artists-grid">
      <router-link
        v-for="ar in result"
        :key="ar.id"
        :to="{ name: 'artist', params: { id: String(ar.id) } }"
        class="artist-card"
      >
        <div class="artist-meta">
          <span class="artist-name">{{ ar.name }}</span>
          <span class="artist-badge mono-stamp">ARTIST</span>
        </div>
        <span class="arrow-glyph">→</span>
      </router-link>
    </div>

    <!-- 专辑查看更多：方封面网格 -->
    <div v-else-if="type === 'albums'">
      <CoverRow
        type="album"
        :items="result"
        sub-text="artist"
        :column-number="5"
        gap="28px 20px"
      />
    </div>

    <!-- 单曲查看更多：曲目列表 -->
    <div v-else-if="type === 'tracks'">
      <TrackList :tracks="result" type="tracklist" />
    </div>

    <!-- 加载更多 -->
    <div v-if="hasMore" class="load-more">
      <button class="load-more-btn mono-stamp" @click="fetchData">
        {{ $t('common.loadMore') || 'LOAD MORE' }}
      </button>
    </div>
  </div>
</template>

<script>
import { mapActions } from 'vuex';
import { search } from '@/api/others';
import { locale } from '@/locale';
import { camelCase } from 'change-case';
import NProgress from 'nprogress';

import TrackList from '@/components/TrackList.vue';
import CoverRow from '@/components/CoverRow.vue';

export default {
  name: 'SearchType',
  components: {
    TrackList,
    CoverRow,
  },
  data() {
    return {
      show: false,
      result: [],
      hasMore: true,
      loading: false,
    };
  },
  computed: {
    keywords() {
      return this.$route.params.keywords ?? '';
    },
    type() {
      return camelCase(this.$route.params.type ?? '');
    },
    typeNameTable() {
      return {
        tracks: locale.t('search.song'),
        albums: locale.t('search.album'),
        artists: locale.t('search.artist'),
      };
    },
  },
  watch: {
    '$route.params.type'() {
      this.resetAndFetch();
    },
    '$route.params.keywords'() {
      this.resetAndFetch();
    },
  },
  created() {
    this.fetchData();
  },
  methods: {
    ...mapActions(['showToast']),
    resetAndFetch() {
      this.result = [];
      this.hasMore = true;
      this.fetchData();
    },
    fetchData() {
      if (this.loading) return;
      this.loading = true;

      const typeTable = {
        tracks: 1,
        albums: 10,
        artists: 100,
      };

      const searchType = typeTable[this.type] || 1;
      NProgress.start();

      search({
        keywords: this.keywords,
        type: searchType,
        offset: this.result.length,
        limit: 30,
        source: 'catalog',
      })
        .then(data => {
          this.loading = false;
          NProgress.done();
          const res = data?.result;
          if (!res) {
            this.hasMore = false;
            this.show = true;
            return;
          }

          this.hasMore = res.hasMore ?? false;

          switch (this.type) {
            case 'artists':
              if (res.artists && res.artists.length > 0) {
                this.result.push(...res.artists);
                if (res.artistCount && this.result.length >= res.artistCount) {
                  this.hasMore = false;
                }
              } else {
                this.hasMore = false;
              }
              break;
            case 'albums':
              if (res.albums && res.albums.length > 0) {
                this.result.push(...res.albums);
                if (res.albumCount && this.result.length >= res.albumCount) {
                  this.hasMore = false;
                }
              } else {
                this.hasMore = false;
              }
              break;
            case 'tracks':
              if (res.songs && res.songs.length > 0) {
                this.result.push(...res.songs);
                if (res.songCount && this.result.length >= res.songCount) {
                  this.hasMore = false;
                }
              } else {
                this.hasMore = false;
              }
              break;
            default:
              this.hasMore = false;
              break;
          }

          this.show = true;
        })
        .catch(err => {
          this.loading = false;
          NProgress.done();
          this.show = true;
          this.showToast(err?.message || 'Load failed');
        });
    },
  },
};
</script>

<style lang="scss" scoped>
.search-type-page {
  padding-bottom: 60px;
}

.masthead {
  padding: 16px 0 28px;
  border-bottom: 1px solid var(--housing-hairline);
  margin-bottom: 28px;

  .view-tag {
    font-family: var(--font-mono);
    font-size: 11px;
    letter-spacing: 0.12em;
    color: var(--ink-soft);
    display: block;
    margin-bottom: 8px;
  }

  .page-title {
    font-size: 1.75rem;
    font-weight: 700;
    color: var(--ink-strong);
    display: flex;
    align-items: baseline;
    gap: 12px;
    margin: 0;

    .type-label {
      color: var(--ink-soft);
      font-weight: 600;
    }

    .query-text {
      color: var(--ink-strong);
    }
  }
}

.artists-grid {
  display: grid;
  grid-template-columns: repeat(auto-fill, minmax(220px, 1fr));
  gap: 12px;
}

.artist-card {
  display: flex;
  align-items: center;
  justify-content: space-between;
  background: var(--housing-elev);
  border: 1px solid var(--housing-hairline);
  border-radius: 6px;
  padding: 12px 16px;
  text-decoration: none;
  transition: background var(--motion-fast) var(--ease-out),
    border-color var(--motion-fast) var(--ease-out);

  &:hover {
    background: oklch(25% 0.008 55);
    border-color: var(--tape-orange);

    .arrow-glyph {
      color: var(--tape-orange);
      transform: translateX(2px);
    }
  }

  .artist-meta {
    display: flex;
    flex-direction: column;
    gap: 4px;
    min-width: 0;
  }

  .artist-name {
    font-size: 14px;
    font-weight: 600;
    color: var(--ink-strong);
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
  }

  .artist-badge {
    font-family: var(--font-mono);
    font-size: 9px;
    letter-spacing: 0.1em;
    color: var(--ink-soft);
  }

  .arrow-glyph {
    font-size: 14px;
    color: var(--ink-soft);
    margin-left: 12px;
    flex-shrink: 0;
    transition: transform var(--motion-fast) var(--ease-out),
      color var(--motion-fast) var(--ease-out);
  }
}

.load-more {
  display: flex;
  justify-content: center;
  margin-top: 40px;

  .load-more-btn {
    background: var(--housing-elev);
    border: 1px solid var(--housing-hairline);
    color: var(--ink-mid);
    font-family: var(--font-mono);
    font-size: 12px;
    letter-spacing: 0.08em;
    padding: 10px 24px;
    border-radius: 6px;
    cursor: pointer;
    transition: all var(--motion-fast) var(--ease-out);

    &:hover {
      background: var(--housing-base);
      border-color: var(--tape-orange);
      color: var(--tape-orange);
    }
  }
}

@media (max-width: 640px) {
  .search-type-page {
    padding-bottom: 28px;
  }

  .masthead {
    padding: 10px 0 18px;
    margin-bottom: 18px;

    .page-title {
      font-size: 1.35rem;
      flex-wrap: wrap;
      gap: 8px;
    }
  }

  .artists-grid {
    grid-template-columns: repeat(2, minmax(0, 1fr));
    gap: 8px;
  }

  .artist-card {
    padding: 10px 12px;
  }
}
</style>
