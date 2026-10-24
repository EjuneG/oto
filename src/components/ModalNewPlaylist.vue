<template>
  <Modal
    class="add-playlist-modal"
    :show="show"
    :close="close"
    title="新建歌单"
    width="25vw"
  >
    <template #default>
      <input
        v-model="title"
        type="text"
        placeholder="歌单标题"
        maxlength="40"
        @keydown.enter="createPlaylist"
      />
    </template>
    <template #footer>
      <button class="primary block" @click="createPlaylist">创建</button>
    </template>
  </Modal>
</template>

<script>
import Modal from '@/components/Modal.vue';
import { locale } from '@/locale';
import { mapMutations, mapState, mapActions } from 'vuex';
import { createPlaylist, addOrRemoveTrackFromPlaylist } from '@/api/playlist';

export default {
  name: 'ModalNewPlaylist',
  components: {
    Modal,
  },
  data() {
    return {
      title: '',
    };
  },
  computed: {
    ...mapState(['modals']),
    show: {
      get() {
        return this.modals.newPlaylistModal.show;
      },
      set(value) {
        this.updateModal({
          modalName: 'newPlaylistModal',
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
  },
  methods: {
    ...mapMutations(['updateModal', 'updateData']),
    ...mapActions(['showToast', 'fetchLikedPlaylist']),
    close() {
      this.show = false;
      this.title = '';
      this.resetAfterCreateAddTrackID();
    },
    createPlaylist() {
      const trimmed = this.title.trim();
      if (!trimmed) return;
      createPlaylist({ name: trimmed }).then(data => {
        if (data.code === 200) {
          if (this.modals.newPlaylistModal.afterCreateAddTrackID !== 0) {
            addOrRemoveTrackFromPlaylist({
              op: 'add',
              pid: data.id,
              tracks: this.modals.newPlaylistModal.afterCreateAddTrackID,
            }).then(res => {
              if (res.body.code === 200) {
                this.showToast(locale.t('toast.savedToPlaylist'));
                this.fetchLikedPlaylist();
              } else {
                this.showToast(res.body.message);
              }
              this.resetAfterCreateAddTrackID();
            });
          }
          this.close();
          this.showToast('成功创建歌单');
          this.updateData({ key: 'libraryPlaylistFilter', value: 'mine' });
          this.fetchLikedPlaylist();
        }
      });
    },
    resetAfterCreateAddTrackID() {
      this.updateModal({
        modalName: 'newPlaylistModal',
        key: 'afterCreateAddTrackID',
        value: 0,
      });
    },
  },
};
</script>

<style lang="scss" scoped>
.add-playlist-modal {
  :deep(.content) {
    display: flex;
    flex-direction: column;
    input[type='text'] {
      width: 100%;
      box-sizing: border-box;
      background: var(--housing-base);
      font-size: 14px;
      border: 1px solid var(--housing-hairline);
      font-weight: 500;
      padding: 10px 12px;
      border-radius: 6px;
      color: var(--ink-strong);
      outline: none;
      &:focus {
        border-color: var(--tape-orange);
      }

      @media (max-width: 768px) {
        font-size: 16px;
      }
    }
  }
}
</style>
