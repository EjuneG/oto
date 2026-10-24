<template>
  <div v-show="show" class="play-history-page">
    <header class="masthead">
      <span class="region-label mono-stamp">SIDE A · A2</span>
      <h1 class="page-title">RECENT LOG</h1>
      <div class="page-meta mono-stamp">{{ trackCount }} TRACKS</div>

      <div v-if="trackCount > 0" class="actions">
        <button class="btn-hardware btn-play" @click="playHistory(false)">
          <svg-icon icon-class="play" />
          <span>{{ $t('common.play') }}</span>
        </button>
        <button class="btn-hardware btn-secondary" @click="playHistory(true)">
          <svg-icon icon-class="shuffle" />
          <span>{{ $t('player.shuffle') }}</span>
        </button>
      </div>
    </header>

    <section class="history-content">
      <TrackList
        v-if="playHistoryList.length > 0"
        :tracks="playHistoryList"
        :column-number="1"
        type="tracklist"
      />
      <div v-else class="empty-block">
        <span class="region-label mono-stamp">EMPTY LOG</span>
        <p class="empty-prompt mono-stamp">PLAY A TRACK TO START THE LOG</p>
      </div>
    </section>
  </div>
</template>

<script>
import { mapState } from 'vuex';
import NProgress from 'nprogress';
import TrackList from '@/components/TrackList.vue';

export default {
  name: 'PlayHistory',
  components: {
    TrackList,
  },
  data() {
    return {
      show: false,
    };
  },
  computed: {
    ...mapState(['liked', 'player']),
    playHistoryList() {
      const all = this.liked.playHistory?.allData || [];
      const week = this.liked.playHistory?.weekData || [];
      return all.length > 0 ? all : week;
    },
    trackCount() {
      return this.playHistoryList.length;
    },
  },
  created() {
    setTimeout(() => {
      if (!this.show) NProgress.start();
    }, 600);
    this.$store
      .dispatch('fetchPlayHistory')
      .finally(() => {
        NProgress.done();
        this.show = true;
      });
  },
  methods: {
    playHistory(shuffle = false) {
      if (!this.playHistoryList.length) return;
      const trackIDs = this.playHistoryList.map(t => t.id);

      if (shuffle) {
        this.$store.state.player.shuffle = true;
        const randomTrack =
          this.playHistoryList[
            Math.floor(Math.random() * this.playHistoryList.length)
          ];
        this.$store.state.player.replacePlaylist(
          trackIDs,
          'history',
          'tracklist',
          randomTrack.id
        );
      } else {
        this.$store.state.player.replacePlaylist(
          trackIDs,
          'history',
          'tracklist',
          'first'
        );
      }
    },
  },
};
</script>

<style lang="scss" scoped>
.play-history-page {
  padding-top: 8px;
  padding-bottom: 64px;
}

/* --- 顶部字标抬头 --- */
.masthead {
  padding: 16px 0 32px;
  border-bottom: 1px solid var(--housing-hairline);

  .region-label {
    margin-bottom: 6px;
    display: inline-block;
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
    margin-bottom: 24px;
    font-variant-numeric: tabular-nums;
  }

  .actions {
    display: flex;
    align-items: center;
    gap: 12px;
  }
}

/* --- 硬件按键 --- */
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
}

/* --- 曲目流水与空状态 --- */
.history-content {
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
  .play-history-page {
    padding-bottom: 28px;
  }

  .masthead {
    padding: 10px 0 20px;

    .page-title {
      font-size: 1.625rem;
    }

    .page-meta {
      margin-bottom: 16px;
    }
  }

  .btn-hardware {
    height: 36px;
    padding: 0 14px;
  }

  .history-content {
    margin-top: 16px;
  }
}
</style>
