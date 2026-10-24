<template>
  <Modal
    class="add-from-link-modal"
    :show="show"
    :close="close"
    :title="$t('linkImport.title')"
    width="30vw"
  >
    <template #default>
      <div v-if="tools.checked && !tools.ytdlp" class="notice">
        <div class="notice-title">{{ $t('linkImport.ytdlpMissing') }}</div>
        <div class="notice-body">{{ $t('linkImport.ytdlpMissingHint') }}</div>
        <button class="notice-link" @click="goToSettings">{{
          $t('linkImport.openSettings')
        }}</button>
      </div>

      <input
        ref="urlInput"
        v-model="url"
        type="text"
        spellcheck="false"
        autocomplete="off"
        :placeholder="$t('linkImport.placeholder')"
        :disabled="busy"
        @keydown.enter.prevent="submit"
      />
      <div class="hint mono-stamp">{{ $t('linkImport.hint') }}</div>

      <div class="field">
        <label class="field-label" for="link-import-playlist">{{
          $t('linkImport.playlistLabel')
        }}</label>
        <HwSelect
          id="link-import-playlist"
          v-model="playlistID"
          :options="playlistOptions"
          :disabled="busy"
          variant="sans"
          surface="base"
          block
        />
      </div>

      <div class="checkbox">
        <input
          id="link-import-play-now"
          v-model="playNow"
          type="checkbox"
          :disabled="busy"
        />
        <label for="link-import-play-now">{{ $t('linkImport.playNow') }}</label>
      </div>

      <div
        v-if="tools.checked && tools.ytdlp && !tools.ffmpeg"
        class="hint hint--warn mono-stamp"
        >{{ $t('linkImport.ffmpegMissingHint') }}</div
      >

      <div v-if="status !== 'idle'" class="job" :class="`job--${status}`">
        <div class="job-row">
          <span class="job-title">{{ jobTitle }}</span>
          <span class="job-percent mono-stamp">{{ percentText }}</span>
        </div>
        <div class="bar">
          <div class="bar-fill" :style="{ width: barWidth }"></div>
        </div>
        <div v-if="status === 'error'" class="job-error">{{ errorText }}</div>
      </div>
    </template>
    <template #footer>
      <button v-if="busy" @click="cancel">{{ $t('linkImport.cancel') }}</button>
      <button class="primary" :disabled="!canSubmit" @click="submit">{{
        busy ? $t('linkImport.working') : $t('linkImport.submit')
      }}</button>
    </template>
  </Modal>
</template>

<script>
import Modal from '@/components/Modal.vue';
import HwSelect from '@/components/HwSelect.vue';
import { locale } from '@/locale';
import { mapActions, mapMutations, mapState } from 'vuex';
import { isAccountLoggedIn } from '@/utils/auth';
import { addOrRemoveTrackFromPlaylist } from '@/api/playlist';

// 主进程负责 resolving / downloading / uploading 三段，加歌单在这边做。
// uploading 这一段对用户显示成「正在存入你的音乐库」——云盘只是管道，不露出来
const BUSY_STATES = [
  'resolving',
  'downloading',
  'uploading',
  'addingToPlaylist',
];
const KNOWN_ERRORS = [
  'invalidUrl',
  'unsupported',
  'unavailable',
  'network',
  'ytdlpMissing',
  'needLogin',
  'upload',
  'failed',
];

export default {
  name: 'ModalAddFromLink',
  components: { Modal, HwSelect },
  data() {
    return {
      url: '',
      playNow: true,
      // 0 = 不进歌单，只添加＋播放
      playlistID: 0,
      // idle | resolving | downloading | uploading | addingToPlaylist | error
      status: 'idle',
      percent: 0,
      title: '',
      error: null,
      // 正在处理的 URL；关掉弹窗任务也继续跑，完成后弹 toast
      activeUrl: '',
      tools: { checked: false, ytdlp: true, ffmpeg: true },
      progressListener: null,
    };
  },
  computed: {
    ...mapState(['modals', 'player', 'data', 'liked', 'settings']),
    show: {
      get() {
        return this.modals.addFromLinkModal.show;
      },
      set(value) {
        this.updateModal({ modalName: 'addFromLinkModal', key: 'show', value });
        this.$store.commit('enableScrolling', !value);
      },
    },
    accountLoggedIn() {
      return isAccountLoggedIn();
    },
    // 自己创建的歌单（含「我喜欢的音乐」），收藏别人的歌单不能往里加歌
    ownPlaylists() {
      const userId = this.data.user?.userId;
      return this.liked.playlists.filter(p => p.creator?.userId === userId);
    },
    playlistOptions() {
      return [
        { value: 0, label: this.$t('linkImport.noPlaylist') },
        ...this.ownPlaylists.map(p => ({ value: p.id, label: p.name })),
      ];
    },
    busy() {
      return BUSY_STATES.includes(this.status);
    },
    canSubmit() {
      return (
        this.accountLoggedIn &&
        !this.busy &&
        /^https?:\/\/\S+$/i.test(this.url.trim())
      );
    },
    jobTitle() {
      const withTitle = key =>
        this.title ? `${this.$t(key)} · ${this.title}` : this.$t(key);
      switch (this.status) {
        case 'resolving':
          return this.$t('linkImport.resolving');
        case 'downloading':
          return withTitle('linkImport.downloading');
        case 'uploading':
          return withTitle('linkImport.uploading');
        case 'addingToPlaylist':
          return withTitle('linkImport.addingToPlaylist');
        case 'error':
          return this.$t('linkImport.errors.title');
        default:
          return '';
      }
    },
    percentText() {
      if (this.status === 'downloading' && this.percent > 0) {
        return `${Math.floor(this.percent)}%`;
      }
      if (['uploading', 'addingToPlaylist'].includes(this.status)) {
        return '100%';
      }
      return '';
    },
    barWidth() {
      if (['uploading', 'addingToPlaylist'].includes(this.status)) {
        return '100%';
      }
      if (this.status === 'downloading') return `${this.percent}%`;
      return '0%';
    },
    errorText() {
      const code = this.error?.code || 'failed';
      const base = this.$t(
        `linkImport.errors.${KNOWN_ERRORS.includes(code) ? code : 'failed'}`
      );
      const detail = this.error?.message?.trim();
      return detail && !['invalidUrl', 'needLogin'].includes(code)
        ? `${base}：${detail}`
        : base;
    },
  },
  watch: {
    show(value) {
      if (value) this.onOpen();
    },
  },
  mounted() {
    const api = window.electronAPI;
    if (!api) return;
    this.progressListener = api.on('link-import:progress', payload => {
      if (!payload || payload.url !== this.activeUrl) return;
      if (!['resolving', 'downloading', 'uploading'].includes(payload.phase)) {
        return;
      }
      this.status = payload.phase;
      if (typeof payload.percent === 'number') this.percent = payload.percent;
      if (payload.title) this.title = payload.title;
    });
  },
  beforeUnmount() {
    if (this.progressListener) {
      window.electronAPI?.removeListener(
        'link-import:progress',
        this.progressListener
      );
    }
  },
  methods: {
    ...mapMutations(['updateModal', 'updateData']),
    ...mapActions(['showToast']),
    async onOpen() {
      if (!this.busy) {
        this.status = 'idle';
        this.error = null;
      }
      // 上次选的歌单还在就默认选它
      const saved = this.data.linkImportPlaylistID;
      this.playlistID = this.ownPlaylists.some(p => p.id === saved) ? saved : 0;
      this.checkTools();
      await this.prefillFromClipboard();
      this.$nextTick(() => this.$refs.urlInput?.focus());
    },
    async checkTools() {
      try {
        const status = await window.electronAPI.invoke('link-import:status');
        this.tools = {
          checked: true,
          ytdlp: status?.ytdlp?.available === true,
          ffmpeg: status?.ffmpeg?.available === true,
        };
      } catch {
        this.tools = { checked: true, ytdlp: false, ffmpeg: false };
      }
    },
    // 剪贴板里正好是个链接就直接填上——用户多半刚从浏览器复制过来
    async prefillFromClipboard() {
      if (this.url.trim() || this.busy) return;
      try {
        const text = (await navigator.clipboard.readText())?.trim();
        if (text && /^https?:\/\/\S+$/i.test(text) && !text.includes('\n')) {
          this.url = text;
        }
      } catch {
        // 没有剪贴板权限或剪贴板里不是文本，忽略
      }
    },
    close() {
      this.show = false;
    },
    goToSettings() {
      this.close();
      this.$router.push({ path: '/settings' });
    },
    apiParams() {
      const params = {};
      const explicitProxy = (this.settings.unmProxyUri || '').trim();
      if (explicitProxy) {
        params.proxy = explicitProxy;
        return params;
      }
      const proxy = this.settings.proxyConfig;
      if (proxy && ['HTTP', 'HTTPS'].includes(proxy.protocol)) {
        params.proxy = `${proxy.protocol}://${proxy.server}:${proxy.port}`;
      }
      return params;
    },
    async submit() {
      const url = this.url.trim();
      if (!this.canSubmit) return;
      const playlistID = this.playlistID;
      const playNow = this.playNow;
      this.activeUrl = url;
      this.status = 'resolving';
      this.percent = 0;
      this.title = '';
      this.error = null;

      let result;
      try {
        result = await window.electronAPI.invoke(
          'link-import:add',
          url,
          this.apiParams()
        );
      } catch (e) {
        result = { ok: false, error: { code: 'failed', message: String(e) } };
      }
      // 期间用户又提交了别的链接，这个结果只管自己那一份
      if (this.activeUrl !== url) return;

      if (!result?.ok) {
        this.activeUrl = '';
        const code = result?.error?.code;
        if (code === 'cancelled') {
          this.status = 'idle';
          return;
        }
        this.status = 'error';
        this.error = result?.error || { code: 'failed', message: '' };
        if (code === 'ytdlpMissing') {
          this.tools = { ...this.tools, checked: true, ytdlp: false };
        }
        if (!this.show) this.showToast(this.errorText);
        return;
      }

      const { songId, title, isPlaylist, playlistId, count } = result;
      if (isPlaylist && playlistId) {
        this.activeUrl = '';
        this.status = 'idle';
        this.url = '';
        await this.$store.dispatch('fetchLikedPlaylist');
        this.showToast(`已导入歌单「${title}」（${count || 0} 首）`);
        this.close();
        this.$router.push(`/playlist/${playlistId}`);
        return;
      }

      const playlist = this.ownPlaylists.find(p => p.id === playlistID);
      let outcome = 'added';
      if (playlist) {
        this.status = 'addingToPlaylist';
        outcome = await this.addToPlaylist(songId, playlist.id);
      }

      this.activeUrl = '';
      this.status = 'idle';
      this.url = '';
      this.updateData({ key: 'linkImportPlaylistID', value: playlistID });
      await this.$store.dispatch('fetchLikedSongs');
      this.$store.dispatch('fetchLikedSongsWithDetails');
      this.$store.dispatch('fetchLikedPlaylist');

      this.showToast(
        locale.t(`linkImport.${outcome}`, {
          name: title,
          playlist: playlist?.name ?? '',
        })
      );
      this.player.addTrackToPlayNext(songId, playNow);
      this.close();
    },
    /** @returns {Promise<'addedToPlaylist'|'duplicateInPlaylist'|'added'>} */
    async addToPlaylist(songId, pid) {
      try {
        const res = await addOrRemoveTrackFromPlaylist({
          op: 'add',
          pid,
          tracks: songId,
        });
        const code = res?.body?.code ?? res?.code;
        if (code === 200) return 'addedToPlaylist';
        // 502 = 歌单内歌曲重复
        if (code === 502) return 'duplicateInPlaylist';
        const message = res?.body?.message ?? res?.message ?? code;
        this.showToast(`${locale.t('linkImport.errors.playlist')}：${message}`);
      } catch (e) {
        this.showToast(`${locale.t('linkImport.errors.playlist')}：${e}`);
      }
      return 'added';
    },
    cancel() {
      if (!this.activeUrl) return;
      window.electronAPI.invoke('link-import:cancel', this.activeUrl);
    },
  },
};
</script>

<style lang="scss" scoped>
.add-from-link-modal {
  :deep(.content) {
    display: flex;
    flex-direction: column;
  }

  input[type='text'] {
    width: 100%;
    box-sizing: border-box;
    background: var(--housing-base);
    font-size: 14px;
    font-family: var(--font-mono);
    border: 1px solid var(--housing-hairline);
    font-weight: 500;
    padding: 9px 12px;
    border-radius: 6px;
    color: var(--ink-strong);
    transition: border-color var(--motion-fast) var(--ease-out);
    &::placeholder {
      color: var(--ink-faint);
    }
    &:focus {
      border-color: var(--tape-orange);
    }
    &:disabled {
      opacity: 0.5;
    }

    @media (max-width: 768px) {
      font-size: 16px;
    }
  }

  .hint {
    margin: 8px 2px 14px;
    line-height: 1.5;
  }
  .hint--warn {
    margin-top: 12px;
    margin-bottom: 0;
    color: var(--tape-orange-bright);
  }

  .field {
    display: flex;
    flex-direction: column;
    gap: 6px;
    margin-bottom: 12px;
  }
  .field-label {
    font-size: 12px;
    font-weight: 500;
    color: var(--ink-mid);
  }

  // Modal.vue 的 primary 按钮没有禁用态，链接没填好时让它明显「按不下去」
  :deep(.footer button.primary:disabled) {
    opacity: 0.4;
    cursor: default;
    &:active {
      transform: none;
    }
  }

  .checkbox {
    display: flex;
    align-items: center;
    user-select: none;
    input[type='checkbox' i] {
      margin: 3px 6px 3px 2px;
    }
    label {
      font-size: 13px;
      color: var(--ink-mid);
    }
  }

  .job {
    margin-top: 16px;
    padding: 12px 14px;
    border-radius: 8px;
    background: var(--housing-elev);
    border: 1px solid var(--housing-hairline);
  }
  .job-row {
    display: flex;
    justify-content: space-between;
    align-items: baseline;
    gap: 12px;
    margin-bottom: 8px;
  }
  .job-title {
    font-size: 13px;
    font-weight: 500;
    color: var(--ink-strong);
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .job-percent {
    flex-shrink: 0;
    color: var(--tape-orange);
  }
  .bar {
    height: 4px;
    border-radius: 2px;
    background: var(--housing-divider);
    overflow: hidden;
  }
  .bar-fill {
    height: 100%;
    background: var(--tape-orange);
    transition: width var(--motion-base) var(--ease-out);
  }
  // 解析、上传、加歌单三段没有百分比，用来回扫的光条表示「还在忙」
  .job--resolving .bar-fill,
  .job--uploading .bar-fill,
  .job--addingToPlaylist .bar-fill {
    width: 30% !important;
    animation: scan 1.1s var(--ease-out) infinite alternate;
  }
  .job--error .bar {
    display: none;
  }
  .job--error .job-row {
    margin-bottom: 4px;
  }
  .job-error {
    font-size: 12px;
    line-height: 1.5;
    color: var(--tape-orange-bright);
    word-break: break-word;
  }

  .notice {
    margin-bottom: 14px;
    padding: 12px 14px;
    border-radius: 8px;
    border: 1px solid var(--tape-orange-soft);
    background: var(--tape-orange-soft);
    .notice-title {
      font-weight: 600;
      font-size: 14px;
      color: var(--tape-orange-bright);
    }
    .notice-body {
      margin-top: 4px;
      font-size: 12px;
      line-height: 1.5;
      color: var(--ink-mid);
    }
    .notice-link {
      margin-top: 8px;
      padding: 4px 10px;
      border-radius: 6px;
      font-size: 12px;
      font-weight: 500;
      color: var(--ink-strong);
      background: var(--housing-elev);
      &:hover {
        color: var(--tape-orange-bright);
      }
    }
  }
}

@keyframes scan {
  from {
    transform: translateX(-100%);
  }
  to {
    transform: translateX(333%);
  }
}
</style>
