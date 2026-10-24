<template>
  <div v-show="show" class="search-page">
    <!-- 顶部音源丝印栏 -->
    <div class="search-source-bar">
      <span class="source-label mono-stamp">SOURCE</span>
      <button
        v-for="src in sources"
        :key="src.id"
        class="source-tab mono-stamp"
        :class="{ active: searchSource === src.id }"
        @click="switchSource(src.id)"
      >
        {{ src.label }}
      </button>
    </div>

    <!-- 01 · IN YOUR LIBRARY 本地秒出区 -->
    <div v-if="hasLocalResults && searchSource === 'catalog'" class="search-section local-section">
      <div class="section-title">
        <div class="title-left">
          <span class="section-badge mono-stamp">01 · IN YOUR LIBRARY</span>
          <span class="section-sub mono-stamp">LOCAL MATCHES</span>
        </div>
      </div>

      <!-- 本地匹配歌手 -->
      <div v-if="localArtists.length > 0" class="sub-block">
        <div class="artists-grid">
          <router-link
            v-for="ar in localArtists"
            :key="ar.id"
            :to="{ name: 'artist', params: { id: String(ar.id) } }"
            class="artist-card"
          >
            <div class="artist-meta">
              <span class="artist-name">{{ ar.name }}</span>
              <span class="artist-badge mono-stamp">LOCAL ARTIST</span>
            </div>
            <span class="arrow-glyph">→</span>
          </router-link>
        </div>
      </div>

      <!-- 本地匹配专辑 -->
      <div v-if="localAlbums.length > 0" class="sub-block">
        <CoverRow
          type="album"
          :items="localAlbums.slice(0, 5)"
          sub-text="artist"
          :column-number="5"
          gap="28px 20px"
        />
      </div>

      <!-- 本地匹配单曲 -->
      <div v-if="localSongs.length > 0" class="sub-block">
        <TrackList :tracks="localSongs" type="tracklist" />
      </div>
    </div>

    <!-- 02 · ARTISTS 歌手铭牌卡 -->
    <div v-if="artists.length > 0 && searchSource === 'catalog'" class="search-section">
      <div class="section-title">
        <div class="title-left">
          <span class="section-badge mono-stamp">02 · ARTISTS</span>
          <span class="section-heading">{{ $t('search.artist') }}</span>
        </div>
        <router-link
          v-if="artists.length > 6"
          :to="`/search/${encodeURIComponent(keywords)}/artists`"
          class="see-more mono-stamp"
        >
          {{ $t('home.seeMore') }} →
        </router-link>
      </div>

      <div class="artists-grid">
        <router-link
          v-for="ar in artists.slice(0, 6)"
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
    </div>

    <!-- 03 · ALBUMS 专辑 -->
    <div v-if="albums.length > 0 && searchSource === 'catalog'" class="search-section">
      <div class="section-title">
        <div class="title-left">
          <span class="section-badge mono-stamp">03 · ALBUMS</span>
          <span class="section-heading">{{ $t('search.album') }}</span>
        </div>
        <router-link
          v-if="albums.length >= 5"
          :to="`/search/${encodeURIComponent(keywords)}/albums`"
          class="see-more mono-stamp"
        >
          {{ $t('home.seeMore') }} →
        </router-link>
      </div>

      <CoverRow
        type="album"
        :items="albums.slice(0, 5)"
        sub-text="artist"
        :column-number="5"
        gap="28px 20px"
      />
    </div>

    <!-- 04 · TRACKS 单曲 -->
    <div v-if="tracks.length > 0" class="search-section">
      <div class="section-title">
        <div class="title-left">
          <span class="section-badge mono-stamp">
            {{ searchSource === 'catalog' ? '04 · TRACKS' : 'RESULTS' }}
          </span>
          <span class="section-heading">{{ $t('search.song') }}</span>
        </div>
        <router-link
          v-if="searchSource === 'catalog' && tracks.length >= 15"
          :to="`/search/${encodeURIComponent(keywords)}/tracks`"
          class="see-more mono-stamp"
        >
          {{ $t('home.seeMore') }} →
        </router-link>
      </div>

      <TrackList :tracks="tracks" type="tracklist" />
    </div>

    <!-- 空结果状态 -->
    <div v-show="!haveResult" class="no-results">
      <div class="no-results-box">
        <svg-icon icon-class="search" />
        <span class="empty-text mono-stamp">
          {{ keywords.length === 0 ? 'ENTER QUERY TO SEARCH' : $t('search.noResult') }}
        </span>
      </div>
    </div>
  </div>
</template>

<script>
import { mapActions } from 'vuex';
import { search } from '@/api/others';
import NProgress from 'nprogress';

import TrackList from '@/components/TrackList.vue';
import CoverRow from '@/components/CoverRow.vue';

export default {
  name: 'Search',
  components: {
    TrackList,
    CoverRow,
  },
  data() {
    return {
      show: false,
      searchSource: 'catalog',
      sources: [
        { id: 'catalog', label: 'CATALOG' },
        { id: 'youtube', label: 'YOUTUBE' },
        { id: 'bilibili', label: 'BILIBILI' },
      ],
      localSongs: [],
      localAlbums: [],
      localArtists: [],
      artists: [],
      albums: [],
      tracks: [],
    };
  },
  computed: {
    keywords() {
      return this.$route.params.keywords ?? '';
    },
    hasLocalResults() {
      return (
        this.localSongs.length > 0 ||
        this.localAlbums.length > 0 ||
        this.localArtists.length > 0
      );
    },
    haveResult() {
      return (
        this.hasLocalResults ||
        this.artists.length > 0 ||
        this.albums.length > 0 ||
        this.tracks.length > 0
      );
    },
  },
  watch: {
    keywords(newKeywords) {
      if (!newKeywords || newKeywords.length === 0) return;
      this.getData();
    },
  },
  created() {
    this.getData();
  },
  methods: {
    ...mapActions(['showToast']),
    switchSource(sourceId) {
      if (this.searchSource === sourceId) return;
      this.searchSource = sourceId;
      if (this.keywords.length > 0) {
        this.getData();
      }
    },
    getData() {
      if (!this.keywords || this.keywords.trim() === '') {
        this.clearResults();
        this.show = true;
        return;
      }

      setTimeout(() => {
        if (!this.show) NProgress.start();
      }, 300);

      const targetKeywords = this.keywords;

      if (this.searchSource !== 'catalog') {
        this.localSongs = [];
        this.localAlbums = [];
        this.localArtists = [];
        this.artists = [];
        this.albums = [];

        search({
          keywords: targetKeywords,
          type: 1,
          limit: 25,
          source: this.searchSource,
        })
          .then(res => {
            if (this.keywords !== targetKeywords) return;
            this.tracks = res?.result?.songs ?? [];
            NProgress.done();
            this.show = true;
          })
          .catch(err => {
            if (this.keywords !== targetKeywords) return;
            NProgress.done();
            this.show = true;
            this.showToast(err?.message || 'Search failed');
          });
        return;
      }

      // CATALOG 极速单请求
      search({
        keywords: targetKeywords,
        type: 1018,
        limit: 20,
        source: 'catalog',
      })
        .then(res => {
          if (this.keywords !== targetKeywords) return;
          const result = res?.result || {};
          this.localSongs = result.localSongs || [];
          this.localAlbums = result.localAlbums || [];
          this.localArtists = result.localArtists || [];
          this.artists = result.artists || [];
          this.albums = result.albums || [];
          this.tracks = result.songs || [];

          NProgress.done();
          this.show = true;
        })
        .catch(err => {
          if (this.keywords !== targetKeywords) return;
          NProgress.done();
          this.show = true;
          this.showToast(err?.message || 'Search failed');
        });
    },
    clearResults() {
      this.localSongs = [];
      this.localAlbums = [];
      this.localArtists = [];
      this.artists = [];
      this.albums = [];
      this.tracks = [];
    },
  },
};
</script>

<style lang="scss" scoped>
.search-page {
  padding-bottom: 60px;
}

.search-source-bar {
  display: flex;
  align-items: center;
  gap: 8px;
  margin-top: 14px;
  padding-bottom: 14px;
  border-bottom: 1px solid var(--housing-hairline);
  overflow-x: auto;
  scrollbar-width: none;
  -webkit-overflow-scrolling: touch;

  &::-webkit-scrollbar {
    display: none;
  }

  .source-label {
    font-family: var(--font-mono);
    font-size: 11px;
    letter-spacing: 0.12em;
    color: var(--ink-faint);
    margin-right: 6px;
    white-space: nowrap;
    flex-shrink: 0;
  }

  .source-tab {
    background: transparent;
    border: 1px solid var(--housing-hairline);
    color: var(--ink-mid);
    font-family: var(--font-mono);
    font-size: 11px;
    letter-spacing: 0.08em;
    padding: 4px 12px;
    border-radius: 4px;
    cursor: pointer;
    white-space: nowrap;
    flex-shrink: 0;
    transition: background var(--motion-fast) var(--ease-out),
      color var(--motion-fast) var(--ease-out),
      border-color var(--motion-fast) var(--ease-out);

    &:hover {
      background: var(--housing-elev);
      color: var(--ink-strong);
    }

    &.active {
      background: var(--tape-orange);
      border-color: var(--tape-orange);
      color: var(--tape-orange-ink);
      font-weight: 600;
    }
  }
}

.search-section {
  margin-top: 40px;

  &.local-section {
    background: var(--housing-elev);
    border: 1px solid var(--housing-hairline);
    border-radius: 8px;
    padding: 20px 22px 24px;

    .sub-block {
      margin-top: 16px;

      &:first-of-type {
        margin-top: 0;
      }
    }
  }
}

.section-title {
  display: flex;
  justify-content: space-between;
  align-items: baseline;
  margin-bottom: 16px;

  .title-left {
    display: flex;
    align-items: baseline;
    gap: 12px;
  }

  .section-badge {
    font-family: var(--font-mono);
    font-size: 11px;
    letter-spacing: 0.12em;
    color: var(--tape-orange);
    font-weight: 600;
  }

  .section-sub {
    font-family: var(--font-mono);
    font-size: 11px;
    letter-spacing: 0.08em;
    color: var(--ink-soft);
  }

  .section-heading {
    font-size: 1.125rem;
    font-weight: 600;
    color: var(--ink-strong);
    letter-spacing: -0.01em;
  }

  .see-more {
    font-family: var(--font-mono);
    font-size: 11px;
    letter-spacing: 0.06em;
    color: var(--ink-mid);
    text-decoration: none;
    transition: color var(--motion-fast) var(--ease-out);

    &:hover {
      color: var(--tape-orange);
    }
  }
}

/* 平面硬件铭牌卡 (Studio Cassette Nameplate) */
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

.no-results {
  display: flex;
  justify-content: center;
  align-items: center;
  min-height: 280px;

  .no-results-box {
    display: flex;
    flex-direction: column;
    align-items: center;
    gap: 12px;
    color: var(--ink-faint);

    .svg-icon {
      width: 28px;
      height: 28px;
      opacity: 0.5;
    }

    .empty-text {
      font-family: var(--font-mono);
      font-size: 12px;
      letter-spacing: 0.12em;
    }
  }
}

@media (max-width: 640px) {
  .search-page {
    padding-bottom: 28px;
  }

  .search-source-bar {
    margin-top: 8px;
    padding-bottom: 10px;
    gap: 6px;

    .source-tab {
      padding: 6px 11px;
    }
  }

  .search-section {
    margin-top: 26px;

    &.local-section {
      padding: 14px 12px 16px;
    }
  }

  .section-title {
    gap: 8px;
    flex-wrap: wrap;
    margin-bottom: 12px;

    .title-left {
      gap: 8px;
      flex-wrap: wrap;
    }

    .section-heading {
      font-size: 1rem;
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
