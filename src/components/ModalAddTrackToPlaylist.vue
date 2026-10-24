<template>
  <Modal
    class="add-track-to-playlist-modal"
    :show="show"
    :close="close"
    :show-footer="false"
    :title="$t('contextMenu.addToPlaylist')"
    width="26vw"
  >
    <template #default>
      <button type="button" class="new-playlist-button" @click="newPlaylist">
        <svg-icon icon-class="plus" />
        <span>{{ $t('library.newPlayList') }}</span>
      </button>
      <div v-if="ownPlaylists.length > 0" class="playlist-list">
        <button
          v-for="(playlist, idx) in ownPlaylists"
          :key="playlist.id"
          type="button"
          class="playlist-row"
          @click="addTrackToPlaylist(playlist.id)"
        >
          <span class="playlist-index mono-stamp">{{ padIndex(idx + 1) }}</span>
          <span class="title">{{ playlist.name }}</span>
          <span class="track-count mono-stamp"
            >{{ playlist.trackCount ?? 0 }} TRK</span
          >
        </button>
      </div>
    </template>
  </Modal>
</template>

<script>
import { mapActions, mapMutations, mapState } from 'vuex';
import Modal from '@/components/Modal.vue';
import { locale } from '@/locale';
import { addOrRemoveTrackFromPlaylist } from '@/api/playlist';

export default {
  name: 'ModalAddTrackToPlaylist',
  components: {
    Modal,
  },
  data() {
    return {
      playlists: [],
    };
  },
  computed: {
    ...mapState(['modals', 'data', 'liked']),
    show: {
      get() {
        return this.modals.addTrackToPlaylistModal.show;
      },
      set(value) {
        this.updateModal({
          modalName: 'addTrackToPlaylistModal',
          key: 'show',
          value,
        });
        if (value) {
          this.$store.commit('enableScrolling', false);
        } else {
          this.$store.commit('enableScrolling', true);
        }
      },
    },
    ownPlaylists() {
      return this.liked.playlists.filter(
        p =>
          p.creator.userId === this.data.user.userId &&
          p.id !== this.data.likedSongPlaylistID
      );
    },
    padDigits() {
      return String(this.ownPlaylists.length).length;
    },
  },
  methods: {
    ...mapMutations(['updateModal']),
    ...mapActions(['showToast']),
    padIndex(n) {
      return String(n).padStart(Math.max(2, this.padDigits), '0');
    },
    close() {
      this.show = false;
    },
    addTrackToPlaylist(playlistID) {
      addOrRemoveTrackFromPlaylist({
        op: 'add',
        pid: playlistID,
        tracks: this.modals.addTrackToPlaylistModal.selectedTrackID,
      }).then(data => {
        if (data.body.code === 200) {
          this.show = false;
          this.showToast(locale.t('toast.savedToPlaylist'));
          this.$store.dispatch('fetchLikedPlaylist');
        } else {
          this.showToast(data.body.message);
        }
      });
    },
    newPlaylist() {
      this.updateModal({
        modalName: 'newPlaylistModal',
        key: 'afterCreateAddTrackID',
        value: this.modals.addTrackToPlaylistModal.selectedTrackID,
      });
      this.close();
      this.updateModal({
        modalName: 'newPlaylistModal',
        key: 'show',
        value: true,
      });
    },
  },
};
</script>

<style lang="scss" scoped>
.new-playlist-button {
  width: 100%;
  box-sizing: border-box;
  display: flex;
  justify-content: center;
  align-items: center;
  gap: 8px;
  font-size: 13.5px;
  font-weight: 600;
  color: var(--ink-strong);
  background: var(--housing-base);
  border: 1px solid var(--housing-hairline);
  border-radius: 6px;
  height: 40px;
  margin-bottom: 12px;
  cursor: pointer;
  transition: background-color var(--motion-fast) var(--ease-out),
    border-color var(--motion-fast) var(--ease-out),
    color var(--motion-fast) var(--ease-out),
    transform var(--motion-fast) var(--ease-out);

  .svg-icon {
    width: 14px;
    height: 14px;
  }

  &:hover {
    color: var(--tape-orange);
    border-color: var(--tape-orange);
    background: var(--tape-orange-soft);
  }

  &:focus-visible {
    outline: 2px solid var(--tape-orange);
    outline-offset: 2px;
  }

  &:active {
    transform: scale(0.99);
  }
}

.playlist-list {
  display: flex;
  flex-direction: column;
  gap: 2px;
}

.playlist-row {
  width: 100%;
  box-sizing: border-box;
  display: flex;
  align-items: center;
  gap: 12px;
  padding: 9px 10px;
  border-radius: 6px;
  background: transparent;
  text-align: left;
  cursor: pointer;
  transition: background-color var(--motion-fast) var(--ease-out);

  &:hover,
  &:focus-visible {
    background: var(--housing-divider);

    .playlist-index {
      color: var(--tape-orange);
    }

    .track-count {
      color: var(--ink-mid);
    }
  }

  &:focus-visible {
    outline: 2px solid var(--tape-orange);
    outline-offset: -2px;
  }

  &:active {
    background: var(--housing-base);
  }

  .playlist-index {
    flex: none;
    min-width: 1.7em;
    color: var(--ink-faint);
    letter-spacing: 0.08em;
    transition: color var(--motion-fast) var(--ease-out);
  }

  .title {
    flex: 1;
    min-width: 0;
    font-size: 14px;
    font-weight: 600;
    line-height: 1.35;
    color: var(--ink-strong);
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
  }

  .track-count {
    flex: none;
    font-size: 0.75rem;
    color: var(--ink-soft);
    font-variant-numeric: tabular-nums;
    transition: color var(--motion-fast) var(--ease-out);
  }
}

@media (max-width: 640px) {
  .playlist-row {
    padding: 12px 10px;
  }
}
</style>
