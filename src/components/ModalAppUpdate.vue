<template>
  <Modal
    class="app-update-modal"
    :show="show"
    :close="handleClose"
    :title="modalTitle"
    :click-outside-hide="!busy"
    width="460px"
  >
    <template #default>
      <div class="version-strip mono-stamp">
        <span class="ver-pill current">v{{ currentVersion }}</span>
        <span class="ver-arrow">→</span>
        <span class="ver-pill latest">v{{ latestVersion }}</span>
        <span v-if="formattedDate" class="ver-date">{{ formattedDate }}</span>
      </div>

      <div class="notes-panel">
        <div class="notes-label mono-stamp">RELEASE NOTES</div>
        <pre class="notes-body">{{ displayNotes }}</pre>
      </div>

      <div v-if="!canAutoUpdate" class="mode-notice mono-stamp">
        当前运行形态（{{ installModeLabel }}）不支持原地覆盖安装，点击下方按钮前往 GitHub Release 下载最新安装包。
      </div>

      <div v-if="phase !== 'idle'" class="progress-panel" :class="`phase--${phase}`">
        <div class="progress-row mono-stamp">
          <span>{{ progressLabel }}</span>
          <span>{{ progressRightText }}</span>
        </div>
        <div class="progress-track">
          <div class="progress-fill" :style="{ width: `${Math.round(percent)}%` }"></div>
        </div>
        <div v-if="errorText" class="progress-error mono-stamp">{{ errorText }}</div>
      </div>
    </template>

    <template #footer>
      <button v-if="!busy" class="hw-modal-btn" @click="skipThisVersion">
        跳过此版本
      </button>
      <button v-if="!busy" class="hw-modal-btn" @click="handleClose">
        稍后再说
      </button>
      <button
        v-if="canAutoUpdate"
        class="primary"
        :disabled="busy"
        @click="installNow"
      >
        {{ busy ? busyButtonText : '立即更新并重启' }}
      </button>
      <button
        v-else
        class="primary"
        :disabled="busy"
        @click="openReleasePage"
      >
        前往 Release 下载
      </button>
    </template>
  </Modal>
</template>

<script>
import Modal from '@/components/Modal.vue';
import { isTauriEnv, tauriInvoke, tauriListen } from '@/tauriBridge';

export default {
  name: 'ModalAppUpdate',
  components: { Modal },
  data() {
    return {
      show: false,
      currentVersion: '',
      latestVersion: '',
      notes: '',
      pubDate: '',
      installMode: 'linux_external',
      canAutoUpdate: false,
      releaseUrl: '',
      phase: 'idle', // idle | downloading | installing | restarting | error
      downloaded: 0,
      total: 0,
      percent: 0,
      errorText: '',
      unlistenProgress: null,
      bootTimer: null,
    };
  },
  computed: {
    busy() {
      return (
        this.phase === 'downloading' ||
        this.phase === 'installing' ||
        this.phase === 'restarting'
      );
    },
    modalTitle() {
      return this.latestVersion
        ? `发现新版本 · v${this.latestVersion}`
        : '发现新版本';
    },
    displayNotes() {
      return (this.notes || '').trim() || '包含稳定性改进与新功能，详见 GitHub Release 页面。';
    },
    formattedDate() {
      if (!this.pubDate) return '';
      const raw = String(this.pubDate);
      const match = raw.match(/\d{4}-\d{2}-\d{2}/);
      return match ? match[0] : '';
    },
    installModeLabel() {
      const map = {
        windows_nsis: 'Windows NSIS',
        linux_appimage: 'Linux AppImage',
        linux_external: 'Linux DEB / 本地编译',
        macos_bundle: 'macOS',
      };
      return map[this.installMode] || this.installMode;
    },
    busyButtonText() {
      if (this.phase === 'installing') return '正在安装…';
      if (this.phase === 'restarting') return '正在重启…';
      return '正在下载…';
    },
    progressLabel() {
      if (this.phase === 'downloading') return 'DOWNLOADING UPDATE PACKAGE';
      if (this.phase === 'installing') return 'VERIFYING & INSTALLING';
      if (this.phase === 'restarting') return 'RESTARTING OTO…';
      if (this.phase === 'error') return 'UPDATE FAILED';
      return '';
    },
    progressRightText() {
      if (this.phase === 'downloading') {
        if (this.total > 0) {
          return `${this.formatBytes(this.downloaded)} / ${this.formatBytes(this.total)} (${Math.round(this.percent)}%)`;
        }
        return this.downloaded > 0 ? this.formatBytes(this.downloaded) : 'CONNECTING…';
      }
      if (this.phase === 'installing' || this.phase === 'restarting') {
        return '100%';
      }
      return '';
    },
  },
  async mounted() {
    if (!isTauriEnv()) return;

    window.addEventListener('oto-open-update-modal', this.handleExternalOpen);
    this.unlistenProgress = await tauriListen('updater:progress', payload => {
      if (!payload || typeof payload !== 'object') return;
      if (payload.phase) this.phase = payload.phase;
      if (typeof payload.downloaded === 'number') this.downloaded = payload.downloaded;
      if (typeof payload.total === 'number') this.total = payload.total;
      if (typeof payload.percent === 'number') this.percent = payload.percent;
      if (payload.error) this.errorText = String(payload.error);
    });

    // 仅在正式发布构建启动后静默检查一次；本地 debug / tauri dev 不自动打扰
    this.bootTimer = window.setTimeout(() => {
      this.silentBootCheck();
    }, 4500);
  },
  beforeUnmount() {
    if (this.bootTimer) {
      window.clearTimeout(this.bootTimer);
      this.bootTimer = null;
    }
    window.removeEventListener('oto-open-update-modal', this.handleExternalOpen);
    if (typeof this.unlistenProgress === 'function') {
      this.unlistenProgress();
      this.unlistenProgress = null;
    }
  },
  methods: {
    formatBytes(bytes) {
      if (!bytes || bytes <= 0) return '0 B';
      const units = ['B', 'KB', 'MB', 'GB'];
      const idx = Math.min(units.length - 1, Math.floor(Math.log(bytes) / Math.log(1024)));
      return `${(bytes / Math.pow(1024, idx)).toFixed(idx >= 2 ? 1 : 0)} ${units[idx]}`;
    },
    applyPayload(res) {
      this.currentVersion = res.currentVersion || '';
      this.latestVersion = res.latestVersion || '';
      this.notes = res.notes || '';
      this.pubDate = res.pubDate || '';
      this.installMode = res.installMode || 'linux_external';
      this.canAutoUpdate = Boolean(res.canAutoUpdate);
      this.releaseUrl = res.releaseUrl || '';
      this.phase = 'idle';
      this.downloaded = 0;
      this.total = 0;
      this.percent = 0;
      this.errorText = '';
    },
    handleExternalOpen(evt) {
      const res = evt?.detail;
      if (!res || !res.available) return;
      this.applyPayload(res);
      this.show = true;
    },
    async silentBootCheck() {
      try {
        const info = await tauriInvoke('updater_get_info');
        if (!info || info.isDebugBuild) return;
        const res = await tauriInvoke('updater_check');
        if (!res || !res.available || !res.latestVersion) return;
        if (res.skippedVersion && res.skippedVersion === res.latestVersion) return;
        this.applyPayload(res);
        this.show = true;
      } catch (err) {
        console.debug('[updater] silent boot check skipped:', err);
      }
    },
    handleClose() {
      if (this.busy) return;
      this.show = false;
    },
    async skipThisVersion() {
      if (this.latestVersion) {
        try {
          await tauriInvoke('updater_skip_version', {
            version: this.latestVersion,
          });
          this.$store.dispatch('showToast', `已跳过版本 v${this.latestVersion}`);
        } catch (err) {
          console.debug('[updater] skip version failed:', err);
        }
      }
      this.show = false;
    },
    async installNow() {
      if (this.busy) return;
      this.phase = 'downloading';
      this.downloaded = 0;
      this.total = 0;
      this.percent = 0;
      this.errorText = '';
      try {
        await tauriInvoke('updater_install');
      } catch (err) {
        this.phase = 'error';
        this.errorText = err?.message || String(err);
      }
    },
    async openReleasePage() {
      if (!this.releaseUrl) return;
      try {
        await tauriInvoke('open_external_url', { url: this.releaseUrl });
        this.show = false;
      } catch (err) {
        this.$store.dispatch('showToast', `打开浏览器失败: ${err?.message || err}`);
      }
    },
  },
};
</script>

<style lang="scss" scoped>
.mono-stamp {
  font-family: var(--font-mono);
  letter-spacing: 0.04em;
}

.version-strip {
  display: flex;
  align-items: center;
  gap: 8px;
  margin-bottom: 14px;
  font-size: 12px;
}

.ver-pill {
  padding: 3px 8px;
  border-radius: 4px;
  border: 1px solid var(--housing-hairline);
  background: var(--housing-base);
  color: var(--ink-mid);

  &.latest {
    border-color: var(--tape-orange);
    background: var(--tape-orange-soft);
    color: var(--tape-orange-bright);
    font-weight: 600;
  }
}

.ver-arrow {
  color: var(--ink-soft);
}

.ver-date {
  margin-left: auto;
  color: var(--ink-soft);
  font-size: 11px;
}

.notes-panel {
  border: 1px solid var(--housing-hairline);
  border-radius: 6px;
  background: var(--housing-base);
  padding: 12px 14px;
}

.notes-label {
  font-size: 10px;
  color: var(--ink-soft);
  margin-bottom: 8px;
}

.notes-body {
  margin: 0;
  font-family: var(--font-sans);
  font-size: 13px;
  line-height: 1.6;
  color: var(--ink-strong);
  white-space: pre-wrap;
  word-break: break-word;
  max-height: 220px;
  overflow-y: auto;
}

.mode-notice {
  margin-top: 12px;
  padding: 10px 12px;
  border-radius: 6px;
  border: 1px solid var(--housing-hairline);
  background: var(--housing-base);
  color: var(--ink-mid);
  font-size: 11px;
  line-height: 1.5;
}

.progress-panel {
  margin-top: 14px;
  padding: 12px;
  border-radius: 6px;
  border: 1px solid var(--housing-hairline);
  background: var(--housing-base);

  &.phase--error {
    border-color: var(--tape-orange);
  }
}

.progress-row {
  display: flex;
  justify-content: space-between;
  align-items: center;
  font-size: 11px;
  color: var(--ink-mid);
  margin-bottom: 8px;
}

.progress-track {
  height: 6px;
  border-radius: 3px;
  background: var(--housing-divider);
  overflow: hidden;
}

.progress-fill {
  height: 100%;
  background: var(--tape-orange);
  transition: width 0.14s ease-out;
}

.progress-error {
  margin-top: 8px;
  font-size: 11px;
  color: var(--tape-orange-bright);
  word-break: break-word;
}
</style>
