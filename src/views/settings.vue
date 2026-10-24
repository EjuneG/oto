<template>
  <div class="settings-page" @click="clickOutside">
    <div class="settings-container">
      <!-- 页面顶部丝印字标 -->
      <div class="settings-masthead">
        <span class="masthead-badge mono-stamp">HARDWARE & SYSTEM CONFIGURATION</span>
        <h1 class="masthead-title">SETTINGS</h1>
      </div>

      <!-- ===================================================================
           01 · LOCAL LIBRARY & STORAGE
           =================================================================== -->
      <section class="settings-section">
        <div class="section-header">
          <span class="section-num mono-stamp">01</span>
          <span class="section-title mono-stamp">LOCAL LIBRARY & STORAGE</span>
        </div>

        <!-- 本地文件夹管理 -->
        <div class="setting-block">
          <div class="block-top">
            <div class="block-title">
              <span>LOCAL MUSIC FOLDERS</span>
              <span class="block-meta mono-stamp">{{ localStats.totalLocalTracks }} TRACKS INDEXED</span>
            </div>
            <div class="block-actions">
              <button
                v-if="isTauri"
                class="hw-btn primary mono-stamp"
                :disabled="scanning"
                @click="pickAndAddFolder"
              >
                + ADD FOLDER
              </button>
              <button class="hw-btn mono-stamp" :disabled="scanning" @click="rescanAllFolders">
                {{ scanning ? 'SCANNING…' : 'RESCAN ALL' }}
              </button>
            </div>
          </div>

          <!-- 路径快速输入栏 -->
          <div class="folder-input-row">
            <input
              v-model="manualPath"
              type="text"
              class="hw-input mono-stamp"
              placeholder="Enter directory path (e.g. ~/Music) and press Enter"
              @keydown.enter="addFolderByManualPath"
            />
            <button class="hw-btn sub-btn mono-stamp" @click="addFolderByManualPath">
              LINK
            </button>
          </div>

          <!-- 已绑定目录列表 -->
          <div class="folders-list">
            <div v-if="folders.length === 0" class="empty-folder-box mono-stamp">
              NO LOCAL MUSIC FOLDERS LINKED YET
            </div>
            <div
              v-for="folder in folders"
              :key="folder.path"
              class="folder-row"
            >
              <div class="folder-info">
                <span class="folder-path" :title="folder.path">{{ folder.path }}</span>
                <span class="folder-count mono-stamp">{{ folder.trackCount }} TRACKS</span>
              </div>
              <button
                class="hw-btn danger mono-stamp"
                @click="removeFolder(folder.path)"
              >
                REMOVE
              </button>
            </div>
          </div>
        </div>

        <!-- 存储与缓存层级分布 -->
        <div class="setting-block storage-block">
          <div class="block-title">
            <span>STORAGE METRICS</span>
          </div>
          <div class="metrics-grid">
            <div class="metric-card">
              <span class="metric-label mono-stamp">LOCAL LINKED</span>
              <span class="metric-value mono-stamp">{{ cacheStats.localCount }}</span>
              <span class="metric-sub mono-stamp">{{ formatBytes(cacheStats.localBytes) }}</span>
            </div>
            <div class="metric-card">
              <span class="metric-label mono-stamp">SAVED LIBRARY</span>
              <span class="metric-value mono-stamp">{{ cacheStats.libraryCount }}</span>
              <span class="metric-sub mono-stamp">{{ formatBytes(cacheStats.libraryBytes) }}</span>
            </div>
            <div class="metric-card highlight">
              <span class="metric-label mono-stamp">TEMP LRU CACHE</span>
              <span class="metric-value mono-stamp">{{ cacheStats.cacheCount }}</span>
              <span class="metric-sub mono-stamp">{{ formatBytes(cacheStats.cacheBytes) }}</span>
            </div>
          </div>
        </div>

        <!-- 缓存上限与清理 -->
        <div class="setting-row">
          <div class="row-left">
            <div class="row-title">{{ $t('settings.cacheLimit.text') }}</div>
            <div class="row-desc mono-stamp">LRU cache eviction threshold for temporary streamed audio</div>
          </div>
          <div class="row-right">
            <HwSelect v-model="cacheLimit" :options="cacheLimitOptions" />
          </div>
        </div>

        <div class="setting-row">
          <div class="row-left">
            <div class="row-title">{{ $t('settings.clearSongsCache') }}</div>
            <div class="row-desc mono-stamp">Purge temporary LRU streamed audio without touching local or saved tracks</div>
          </div>
          <div class="row-right">
            <button class="hw-btn mono-stamp" @click="clearTempCache">
              CLEAR TEMP CACHE
            </button>
          </div>
        </div>

        <!-- 跨系统 / 20TB Google Drive Cloud Vault 母库同步 -->
        <div class="setting-block">
          <div class="block-top">
            <div class="block-title">
              <span>CLOUD VAULT · DUAL-BOOT &amp; GOOGLE DRIVE SYNC</span>
              <span class="block-meta mono-stamp">
                {{ vault.snapshotExists ? 'SNAPSHOT READY' : 'NOT SYNCED YET' }}
              </span>
            </div>
            <div class="block-actions">
              <button
                v-if="isTauri"
                class="hw-btn mono-stamp"
                :disabled="vaultSyncing"
                @click="pickVaultFolder"
              >
                BROWSE VAULT
              </button>
              <button
                class="hw-btn primary mono-stamp"
                :disabled="vaultSyncing"
                @click="syncVaultNow"
              >
                {{ vaultSyncing ? 'SYNCING…' : 'SYNC VAULT NOW' }}
              </button>
            </div>
          </div>

          <div class="row-desc mono-stamp" style="margin-bottom: 12px;">
            Lock-free SQLite snapshot merge + permanent audio/cover vault for Linux &amp; Windows dual-boot (e.g. G:\My Drive\OtoVault or ~/OtoVault)
          </div>

          <div class="folder-input-row">
            <input
              v-model="vaultDirInput"
              type="text"
              class="hw-input mono-stamp"
              placeholder="G:\My Drive\OtoVault or ~/OtoVault"
              @keydown.enter="syncVaultNow"
            />
            <button
              class="hw-btn sub-btn mono-stamp"
              :disabled="vaultSyncing"
              @click="syncVaultNow"
            >
              APPLY &amp; SYNC
            </button>
          </div>
        </div>
      </section>

      <!-- ===================================================================
           02 · ENGINE & NETWORK
           =================================================================== -->
      <section class="settings-section">
        <div class="section-header">
          <span class="section-num mono-stamp">02</span>
          <span class="section-title mono-stamp">ENGINE & NETWORK</span>
        </div>

        <!-- 外部工具依赖检测 -->
        <div class="setting-row">
          <div class="row-left">
            <div class="row-title">STREAM & TRANSCODE TOOLS</div>
            <div class="row-desc mono-stamp">Audio extraction and tag embedding binaries</div>
          </div>
          <div class="row-right badges-group">
            <div class="tool-badge mono-stamp" :class="{ ready: engineStatus.ytdlp.available }">
              <span class="badge-dot"></span>
              YT-DLP: {{ engineStatus.ytdlp.available ? (engineStatus.ytdlp.version || 'READY') : 'NOT FOUND' }}
            </div>
            <div class="tool-badge mono-stamp" :class="{ ready: engineStatus.ffmpeg.available }">
              <span class="badge-dot"></span>
              FFMPEG: {{ engineStatus.ffmpeg.available ? (engineStatus.ffmpeg.version || 'READY') : 'NOT FOUND' }}
            </div>
          </div>
        </div>

        <!-- 自定义 yt-dlp 路径 -->
        <div class="setting-row vertical-layout">
          <div class="row-left">
            <div class="row-title">YT-DLP EXECUTABLE PATH</div>
            <div class="row-desc mono-stamp">Specify custom yt-dlp binary location (leave blank for auto-discovery)</div>
          </div>
          <div class="row-full">
            <input
              v-model="unmYtDlExe"
              type="text"
              class="hw-input mono-stamp"
              placeholder="/usr/bin/yt-dlp or ~/.local/bin/yt-dlp"
            />
          </div>
        </div>

        <!-- 代理设置 -->
        <div class="setting-row vertical-layout">
          <div class="row-left">
            <div class="row-title">PROXY URI</div>
            <div class="row-desc mono-stamp">HTTP/SOCKS proxy for YouTube/LRCLIB requests (e.g. http://127.0.0.1:7890; leave blank to follow system GNOME proxy)</div>
          </div>
          <div class="row-full">
            <input
              v-model="unmProxyUri"
              type="text"
              class="hw-input mono-stamp"
              placeholder="http://127.0.0.1:7890 (optional)"
            />
          </div>
        </div>

        <!-- 局域网与 iOS / 手机 Web 宿主服务 -->
        <div class="setting-block web-host-block">
          <div class="block-top">
            <div class="block-title">
              <span>LAN &amp; MOBILE WEB HOST (iOS / BROWSER)</span>
              <div class="tool-badge mono-stamp" :class="{ ready: webHost.running }">
                <span class="badge-dot"></span>
                {{ webHost.running ? `ONLINE · PORT ${webHost.port}` : (webHost.enabled ? 'ERROR' : 'DISABLED') }}
              </div>
            </div>
            <div class="block-actions">
              <label class="hw-switch" title="Enable LAN / Mobile Web Server">
                <input
                  :checked="webHost.enabled"
                  type="checkbox"
                  @change="toggleWebHost($event.target.checked)"
                />
                <span class="slider"></span>
              </label>
            </div>
          </div>

          <div class="row-desc mono-stamp" style="margin-bottom: 12px;">
            Stream your library &amp; YouTube catalog to iPhone Safari / mobile browsers over LAN or Tailscale (PC handles proxy &amp; yt-dlp)
          </div>

          <div class="folder-input-row">
            <input
              v-model.number="webHostPortInput"
              type="number"
              min="1024"
              max="65535"
              class="hw-input mono-stamp"
              placeholder="18420"
              @keydown.enter="applyWebHostPort"
            />
            <button class="hw-btn sub-btn mono-stamp" @click="applyWebHostPort">
              SET PORT
            </button>
          </div>

          <div v-if="webHost.error" class="empty-folder-box mono-stamp" style="color: var(--tape-orange);">
            {{ webHost.error }}
          </div>

          <div v-else-if="webHost.running && webHost.urls.length > 0" class="folders-list">
            <div
              v-for="url in webHost.urls"
              :key="url"
              class="folder-row"
            >
              <div class="folder-info">
                <span class="folder-path mono-stamp">{{ url }}</span>
                <span class="folder-count mono-stamp">
                  {{ url.includes('127.0.0.1') ? 'LOCALHOST' : (url.includes('://100.') ? 'TAILSCALE' : 'LAN / WI-FI') }}
                </span>
              </div>
              <button
                class="hw-btn mono-stamp"
                @click="copyWebHostUrl(url)"
              >
                COPY URL
              </button>
            </div>
          </div>
        </div>
      </section>

      <!-- ===================================================================
           03 · INTERFACE & LYRICS
           =================================================================== -->
      <section class="settings-section">
        <div class="section-header">
          <span class="section-num mono-stamp">03</span>
          <span class="section-title mono-stamp">INTERFACE & LYRICS</span>
        </div>

        <div class="setting-row">
          <div class="row-left">
            <div class="row-title">{{ $t('settings.language') }}</div>
            <div class="row-desc mono-stamp">System interface locale</div>
          </div>
          <div class="row-right">
            <HwSelect v-model="lang" :options="langOptions" />
          </div>
        </div>

        <div class="setting-row">
          <div class="row-left">
            <div class="row-title">{{ $t('settings.lyricFontSize.text') }}</div>
            <div class="row-desc mono-stamp">Active lyrics display size</div>
          </div>
          <div class="row-right">
            <HwSelect v-model="lyricFontSize" :options="lyricFontSizeOptions" />
          </div>
        </div>

        <div class="setting-row">
          <div class="row-left">
            <div class="row-title">{{ $t('settings.showLyricsTime') }}</div>
            <div class="row-desc mono-stamp">Display timecode timestamp alongside synced lines</div>
          </div>
          <div class="row-right">
            <label class="hw-switch">
              <input v-model="showLyricsTime" type="checkbox" />
              <span class="slider"></span>
            </label>
          </div>
        </div>

        <div class="setting-row">
          <div class="row-left">
            <div class="row-title">{{ $t('settings.showLyricsTranslation') }}</div>
            <div class="row-desc mono-stamp">Show translated lyric lines when available</div>
          </div>
          <div class="row-right">
            <label class="hw-switch">
              <input v-model="showLyricsTranslation" type="checkbox" />
              <span class="slider"></span>
            </label>
          </div>
        </div>
      </section>

      <!-- ===================================================================
           04 · SHORTCUTS
           =================================================================== -->
      <section class="settings-section">
        <div class="section-header">
          <span class="section-num mono-stamp">04</span>
          <span class="section-title mono-stamp">SHORTCUTS</span>
        </div>

        <div
          id="shortcut-table"
          class="shortcut-table"
          tabindex="0"
          @keydown="handleShortcutKeydown"
        >
          <div class="table-head mono-stamp">
            <div class="col col-action">ACTION</div>
            <div class="col col-key">SHORTCUT KEY</div>
          </div>

          <div
            v-for="shortcut in settings.shortcuts"
            :key="shortcut.id"
            class="table-row"
          >
            <div class="col col-action">{{ shortcut.name }}</div>
            <div class="col col-key">
              <div
                class="key-badge mono-stamp"
                :class="{
                  active: shortcutInput.id === shortcut.id && shortcutInput.type === 'shortcut',
                }"
                @click.stop="readyToRecordShortcut(shortcut.id, 'shortcut')"
              >
                {{
                  shortcutInput.id === shortcut.id &&
                  shortcutInput.type === 'shortcut' &&
                  recordedShortcutComputed !== ''
                    ? formatShortcut(recordedShortcutComputed)
                    : formatShortcut(shortcut.shortcut)
                }}
              </div>
            </div>
          </div>

          <div class="shortcut-actions">
            <button class="hw-btn mono-stamp" @click="restoreDefaultShortcuts">
              RESTORE DEFAULTS
            </button>
          </div>
        </div>
      </section>

      <!-- 底部极简版号与架构说明 -->
      <footer class="settings-footer mono-stamp">
        <span class="brand">OTO v2.0</span>
        <span class="sep">·</span>
        <span class="desc">STUDIO CASSETTE HARDWARE ARCHITECTURE</span>
        <span class="sep">·</span>
        <span class="author">BY EJUNEG</span>
      </footer>
    </div>
  </div>
</template>

<script>
import { mapState, mapActions } from 'vuex';
import { isTauriEnv, tauriInvoke } from '@/tauriBridge';
import HwSelect from '@/components/HwSelect.vue';

const validShortcutCodes = ['=', '-', '~', '[', ']', ';', "'", ',', '.', '/'];

export default {
  name: 'Settings',
  components: {
    HwSelect,
  },
  data() {
    return {
      scanning: false,
      manualPath: '',
      folders: [],
      localStats: {
        totalLocalTracks: 0,
      },
      cacheStats: {
        localBytes: 0,
        localCount: 0,
        libraryBytes: 0,
        libraryCount: 0,
        cacheBytes: 0,
        cacheCount: 0,
      },
      engineStatus: {
        ytdlp: { available: false, version: '' },
        ffmpeg: { available: false, version: '' },
      },
      webHost: {
        enabled: true,
        running: false,
        port: 18420,
        urls: [],
        error: null,
      },
      webHostPortInput: 18420,
      vaultSyncing: false,
      vaultDirInput: '',
      vault: {
        baseDir: '',
        vaultDir: '',
        snapshotExists: false,
        lastSyncMs: 0,
      },
      shortcutInput: {
        id: '',
        type: '',
        recording: false,
      },
      recordedShortcut: [],
    };
  },
  computed: {
    ...mapState(['settings']),
    isTauri() {
      return isTauriEnv();
    },
    isLinux() {
      return typeof process !== 'undefined' && process.platform === 'linux';
    },
    recordedShortcutComputed() {
      let shortcut = [];
      this.recordedShortcut.forEach(e => {
        if (e.keyCode >= 65 && e.keyCode <= 90) {
          shortcut.push(e.code.replace('Key', ''));
        } else if (e.key === 'Meta') {
          shortcut.push('Command');
        } else if (['Alt', 'Control', 'Shift'].includes(e.key)) {
          shortcut.push(e.key);
        } else if (e.keyCode >= 48 && e.keyCode <= 57) {
          shortcut.push(e.code.replace('Digit', ''));
        } else if (e.keyCode >= 112 && e.keyCode <= 123) {
          shortcut.push(e.code);
        } else if (['ArrowRight', 'ArrowLeft', 'ArrowUp', 'ArrowDown'].includes(e.key)) {
          shortcut.push(e.code.replace('Arrow', ''));
        } else if (validShortcutCodes.includes(e.key)) {
          shortcut.push(e.key);
        }
      });
      const sortTable = {
        Control: 1,
        Shift: 2,
        Alt: 3,
        Command: 4,
      };
      shortcut = shortcut.sort((a, b) => {
        if (!sortTable[a] || !sortTable[b]) return 0;
        return sortTable[a] - sortTable[b];
      });
      return shortcut.join('+');
    },

    cacheLimitOptions() {
      return [
        { value: false, label: this.$t('settings.cacheLimit.none') },
        { value: 512, label: '512 MB' },
        { value: 1024, label: '1 GB' },
        { value: 2048, label: '2 GB (Default)' },
        { value: 5120, label: '5 GB' },
        { value: 10240, label: '10 GB' },
      ];
    },
    langOptions() {
      return [
        { value: 'zh-CN', label: '🇨🇳 简体中文' },
        { value: 'en', label: '🇬🇧 English' },
        { value: 'zh-TW', label: '繁體中文' },
        { value: 'tr', label: '🇹🇷 Türkçe' },
      ];
    },
    lyricFontSizeOptions() {
      return [
        { value: 16, label: '16 px (Compact)' },
        { value: 22, label: '22 px (Regular)' },
        { value: 28, label: '28 px (Default)' },
        { value: 36, label: '36 px (Large)' },
      ];
    },
    lang: {
      get() {
        return this.settings.lang;
      },
      set(lang) {
        this.$i18n.locale = lang;
        this.$store.commit('changeLang', lang);
      },
    },
    lyricFontSize: {
      get() {
        return Number(this.settings.lyricFontSize ?? 28) || 28;
      },
      set(value) {
        this.$store.commit('changeLyricFontSize', value);
      },
    },
    cacheLimit: {
      get() {
        const raw = this.settings.cacheLimit;
        if (raw === false) return false;
        const num = Number(raw);
        const legacyMap = {
          500: 512,
          1000: 1024,
          2000: 2048,
          5000: 5120,
          10000: 10240,
        };
        return legacyMap[num] || num || 2048;
      },
      set(value) {
        this.$store.commit('updateSettings', {
          key: 'cacheLimit',
          value,
        });
        tauriInvoke('set_cache_limit', {
          limitMb: value === false ? null : Number(value),
        })
          .then(() => this.fetchCacheStats())
          .catch(() => {});
      },
    },
    showLyricsTime: {
      get() {
        return this.settings.showLyricsTime ?? false;
      },
      set(value) {
        this.$store.commit('updateSettings', {
          key: 'showLyricsTime',
          value,
        });
      },
    },
    showLyricsTranslation: {
      get() {
        return this.settings.showLyricsTranslation ?? true;
      },
      set(value) {
        this.$store.commit('updateSettings', {
          key: 'showLyricsTranslation',
          value,
        });
      },
    },
    unmYtDlExe: {
      get() {
        return this.settings.unmYtDlExe || '';
      },
      set(value) {
        this.$store.commit('updateSettings', {
          key: 'unmYtDlExe',
          value: value.trim(),
        });
      },
    },
    unmProxyUri: {
      get() {
        return this.settings.unmProxyUri || '';
      },
      set(value) {
        this.$store.commit('updateSettings', {
          key: 'unmProxyUri',
          value: value.trim(),
        });
      },
    },
  },
  created() {
    this.loadAllData();
  },
  activated() {
    this.loadAllData();
  },
  methods: {
    ...mapActions(['showToast']),
    loadAllData() {
      const currentLimit = this.cacheLimit;
      tauriInvoke('set_cache_limit', {
        limitMb: currentLimit === false ? null : Number(currentLimit),
      }).catch(() => {});
      this.fetchFolders();
      this.fetchCacheStats();
      this.fetchEngineStatus();
      this.fetchWebHostStatus();
      this.fetchVaultStatus();
    },
    async fetchVaultStatus() {
      try {
        const res = await tauriInvoke('ipc_invoke', {
          channel: 'vault:status',
          args: [],
        });
        if (res) {
          this.vault = {
            baseDir: res.baseDir || '',
            vaultDir: res.vaultDir || '',
            snapshotExists: Boolean(res.snapshotExists),
            lastSyncMs: res.lastSyncMs || 0,
          };
          if (res.vaultDir && !this.vaultDirInput) {
            this.vaultDirInput = res.vaultDir;
          }
        }
      } catch (e) {
        console.debug('vault:status error:', e);
      }
    },
    async pickVaultFolder() {
      try {
        const picked = await tauriInvoke('local_pick_folder');
        if (!picked) return;
        this.vaultDirInput = picked;
        await this.syncVaultNow();
      } catch (e) {
        this.showToast(`Pick Vault failed: ${e?.message || e}`);
      }
    },
    async syncVaultNow() {
      const target = (this.vaultDirInput || this.vault.vaultDir || '').trim();
      if (!target) {
        this.showToast('Please enter or select a Cloud Vault directory first');
        return;
      }
      this.vaultSyncing = true;
      try {
        const res = await tauriInvoke('ipc_invoke', {
          channel: 'vault:sync',
          args: [{ vaultDir: target }],
        });
        if (res && res.ok) {
          this.showToast(
            `Vault Synced (+${res.audioPushed || 0}/-${res.audioPulled || 0} audio)`
          );
          this.refreshLibraryStores();
          this.fetchCacheStats();
          this.fetchVaultStatus();
        }
      } catch (e) {
        this.showToast(`Vault sync error: ${e?.message || e}`);
      } finally {
        this.vaultSyncing = false;
      }
    },
    async fetchWebHostStatus() {
      try {
        const res = await tauriInvoke('web_host_status');
        if (res) {
          this.webHost = {
            enabled: res.enabled ?? true,
            running: Boolean(res.running),
            port: res.port || 18420,
            urls: res.urls || [],
            error: res.error || null,
          };
          this.webHostPortInput = this.webHost.port;
        }
      } catch (e) {
        console.debug('web_host_status error:', e);
      }
    },
    async toggleWebHost(enabled) {
      try {
        const port = Number(this.webHostPortInput) || this.webHost.port || 18420;
        const res = await tauriInvoke('web_host_configure', {
          enabled: Boolean(enabled),
          port,
        });
        if (res) {
          this.webHost = {
            enabled: res.enabled ?? Boolean(enabled),
            running: Boolean(res.running),
            port: res.port || port,
            urls: res.urls || [],
            error: res.error || null,
          };
          this.webHostPortInput = this.webHost.port;
          this.showToast(
            this.webHost.running
              ? `Web Host active on port ${this.webHost.port}`
              : 'Web Host stopped'
          );
        }
      } catch (e) {
        this.showToast(`Web Host error: ${e?.message || e}`);
      }
    },
    async applyWebHostPort() {
      const port = Number(this.webHostPortInput);
      if (!Number.isFinite(port) || port < 1024 || port > 65535) {
        this.showToast('Port must be between 1024 and 65535');
        return;
      }
      await this.toggleWebHost(true);
    },
    async copyWebHostUrl(url) {
      try {
        await navigator.clipboard.writeText(url);
        this.showToast(`Copied: ${url}`);
      } catch {
        this.showToast(url);
      }
    },
    formatBytes(bytes) {
      if (!bytes || bytes === 0) return '0 B';
      const k = 1024;
      const sizes = ['B', 'KB', 'MB', 'GB', 'TB'];
      const i = Math.floor(Math.log(bytes) / Math.log(k));
      return `${(bytes / Math.pow(k, i)).toFixed(1)} ${sizes[i]}`;
    },
    async fetchFolders() {
      try {
        const res = await tauriInvoke('local_get_folders');
        if (res) {
          this.folders = res.folders || [];
          this.localStats.totalLocalTracks = res.totalLocalTracks || 0;
        }
      } catch (e) {
        console.debug('local_get_folders error:', e);
      }
    },
    async fetchCacheStats() {
      try {
        const res = await tauriInvoke('get_cache_stats');
        if (res) {
          this.cacheStats = {
            localBytes: res.localBytes || 0,
            localCount: res.localCount || 0,
            libraryBytes: res.libraryBytes || 0,
            libraryCount: res.libraryCount || 0,
            cacheBytes: res.cacheBytes || 0,
            cacheCount: res.cacheCount || 0,
          };
        }
      } catch (e) {
        console.debug('get_cache_stats error:', e);
      }
    },
    async fetchEngineStatus() {
      try {
        const res = await tauriInvoke('ipc_invoke', {
          channel: 'link-import:status',
          args: [],
        });
        if (res) {
          this.engineStatus = {
            ytdlp: res.ytdlp || { available: false, version: '' },
            ffmpeg: res.ffmpeg || { available: false, version: '' },
          };
        }
      } catch (e) {
        console.debug('link-import:status error:', e);
      }
    },
    async pickAndAddFolder() {
      try {
        const picked = await tauriInvoke('local_pick_folder');
        if (!picked) return;
        await this.addFolder(picked);
      } catch (e) {
        this.showToast(`Pick folder failed: ${e?.message || e}`);
      }
    },
    async addFolderByManualPath() {
      const p = this.manualPath.trim();
      if (!p) return;
      this.manualPath = '';
      await this.addFolder(p);
    },
    async addFolder(path) {
      this.scanning = true;
      try {
        const res = await tauriInvoke('local_add_folder', { path });
        if (res && res.ok) {
          this.folders = res.folders || [];
          this.localStats.totalLocalTracks = res.totalLocalTracks || 0;
          this.showToast(`Linked: ${res.scanned} tracks indexed`);
          this.refreshLibraryStores();
          this.fetchCacheStats();
        } else {
          this.showToast('Failed to link directory');
        }
      } catch (e) {
        this.showToast(`Add folder error: ${e?.message || e}`);
      } finally {
        this.scanning = false;
      }
    },
    async removeFolder(path) {
      try {
        const res = await tauriInvoke('local_remove_folder', { path });
        if (res && res.ok) {
          this.folders = res.folders || [];
          this.localStats.totalLocalTracks = res.totalLocalTracks || 0;
          this.showToast('Folder unlinked');
          this.refreshLibraryStores();
          this.fetchCacheStats();
        }
      } catch (e) {
        this.showToast(`Remove error: ${e?.message || e}`);
      }
    },
    async rescanAllFolders() {
      this.scanning = true;
      try {
        const res = await tauriInvoke('local_rescan');
        if (res && res.ok) {
          this.folders = res.folders || [];
          this.localStats.totalLocalTracks = res.totalLocalTracks || 0;
          this.showToast(`Rescan complete: ${res.scanned} tracks active`);
          this.refreshLibraryStores();
          this.fetchCacheStats();
        }
      } catch (e) {
        this.showToast(`Rescan error: ${e?.message || e}`);
      } finally {
        this.scanning = false;
      }
    },
    refreshLibraryStores() {
      this.$store.dispatch('fetchLocalMusic').catch(() => {});
      this.$store.dispatch('fetchLikedAlbums').catch(() => {});
      this.$store.dispatch('fetchLikedArtists').catch(() => {});
    },
    async clearTempCache() {
      try {
        await tauriInvoke('clear_lru_cache');
        this.showToast('Temp cache cleared');
        this.fetchCacheStats();
      } catch (e) {
        this.showToast(`Clear error: ${e?.message || e}`);
      }
    },
    clickOutside() {
      this.exitRecordShortcut();
    },
    formatShortcut(shortcut) {
      if (!shortcut) return '';
      shortcut = shortcut
        .replaceAll('+', ' + ')
        .replace('Up', '↑')
        .replace('Down', '↓')
        .replace('Right', '→')
        .replace('Left', '←');
      if (this.settings.lang === 'zh-CN') {
        shortcut = shortcut.replace('Space', '空格');
      } else if (this.settings.lang === 'zh-TW') {
        shortcut = shortcut.replace('Space', '空白鍵');
      }
      return shortcut.replace('CommandOrControl', 'Ctrl');
    },
    readyToRecordShortcut(id, type) {
      this.shortcutInput = { id, type, recording: true };
      this.recordedShortcut = [];
    },
    handleShortcutKeydown(e) {
      if (!this.shortcutInput.recording) return;
      e.preventDefault();
      if (this.recordedShortcut.find(s => s.keyCode === e.keyCode)) return;
      this.recordedShortcut.push(e);
      if (
        (e.keyCode >= 65 && e.keyCode <= 90) ||
        (e.keyCode >= 48 && e.keyCode <= 57) ||
        (e.keyCode >= 112 && e.keyCode <= 123) ||
        ['ArrowRight', 'ArrowLeft', 'ArrowUp', 'ArrowDown'].includes(e.key) ||
        validShortcutCodes.includes(e.key)
      ) {
        this.saveShortcut();
      }
    },
    saveShortcut() {
      const { id, type } = this.shortcutInput;
      const payload = {
        id,
        type,
        shortcut: this.recordedShortcutComputed,
      };
      this.$store.commit('updateShortcut', payload);
      this.showToast('Shortcut updated');
      this.recordedShortcut = [];
      this.exitRecordShortcut();
    },
    exitRecordShortcut() {
      if (!this.shortcutInput.recording) return;
      this.shortcutInput = { id: '', type: '', recording: false };
      this.recordedShortcut = [];
    },
    restoreDefaultShortcuts() {
      this.$store.commit('restoreDefaultShortcuts');
      this.showToast('Default shortcuts restored');
    },
  },
};
</script>

<style lang="scss" scoped>
.settings-page {
  display: flex;
  justify-content: center;
  padding: 24px 0 80px;
}

.settings-container {
  width: 100%;
  max-width: 760px;
}

/* 顶部抬头 */
.settings-masthead {
  padding-bottom: 24px;
  border-bottom: 1px solid var(--housing-hairline);
  margin-bottom: 36px;

  .masthead-badge {
    font-family: var(--font-mono);
    font-size: 11px;
    letter-spacing: 0.14em;
    color: var(--tape-orange);
    display: block;
    margin-bottom: 6px;
  }

  .masthead-title {
    font-size: 2rem;
    font-weight: 800;
    letter-spacing: -0.02em;
    color: var(--ink-strong);
    margin: 0;
  }
}

/* 硬件分区 */
.settings-section {
  margin-top: 44px;
  padding-bottom: 32px;
  border-bottom: 1px solid var(--housing-hairline);

  &:first-of-type {
    margin-top: 0;
  }
}

.section-header {
  display: flex;
  align-items: baseline;
  gap: 10px;
  margin-bottom: 24px;

  .section-num {
    font-family: var(--font-mono);
    font-size: 12px;
    font-weight: 700;
    color: var(--tape-orange);
    letter-spacing: 0.08em;
  }

  .section-title {
    font-family: var(--font-mono);
    font-size: 13px;
    font-weight: 600;
    color: var(--ink-mid);
    letter-spacing: 0.1em;
  }
}

/* 单行设置 */
.setting-row {
  display: flex;
  justify-content: space-between;
  align-items: center;
  padding: 14px 0;
  border-bottom: 1px solid oklch(25% 0.006 55 / 0.4);

  &:last-child {
    border-bottom: none;
  }

  &.vertical-layout {
    flex-direction: column;
    align-items: flex-start;
    gap: 10px;

    .row-full {
      width: 100%;
    }
  }

  .row-left {
    display: flex;
    flex-direction: column;
    gap: 4px;
  }

  .row-title {
    font-size: 14px;
    font-weight: 600;
    color: var(--ink-strong);
  }

  .row-desc {
    font-family: var(--font-mono);
    font-size: 11px;
    letter-spacing: 0.04em;
    color: var(--ink-soft);
  }
}

/* 模块容器 */
.setting-block {
  background: var(--housing-elev);
  border: 1px solid var(--housing-hairline);
  border-radius: 6px;
  padding: 18px 20px;
  margin-bottom: 20px;

  .block-top {
    display: flex;
    justify-content: space-between;
    align-items: center;
    margin-bottom: 14px;
  }

  .block-title {
    display: flex;
    align-items: baseline;
    gap: 10px;
    font-size: 13px;
    font-weight: 700;
    color: var(--ink-strong);
    letter-spacing: 0.04em;

    .block-meta {
      font-family: var(--font-mono);
      font-size: 10px;
      color: var(--tape-orange);
      font-weight: 600;
    }
  }

  .block-actions {
    display: flex;
    gap: 8px;
  }
}

/* 路径输入框 */
.folder-input-row {
  display: flex;
  gap: 8px;
  margin-bottom: 14px;

  .hw-input {
    flex: 1;
  }
}

/* 文件夹列表 */
.folders-list {
  display: flex;
  flex-direction: column;
  gap: 8px;

  .empty-folder-box {
    font-family: var(--font-mono);
    font-size: 11px;
    letter-spacing: 0.08em;
    color: var(--ink-faint);
    padding: 16px;
    text-align: center;
    background: var(--housing-base);
    border: 1px dashed var(--housing-hairline);
    border-radius: 4px;
  }

  .folder-row {
    display: flex;
    justify-content: space-between;
    align-items: center;
    padding: 10px 14px;
    background: var(--housing-base);
    border: 1px solid var(--housing-hairline);
    border-radius: 4px;

    .folder-info {
      display: flex;
      align-items: baseline;
      gap: 12px;
      min-width: 0;
      flex: 1;
      margin-right: 12px;
    }

    .folder-path {
      font-family: var(--font-mono);
      font-size: 12px;
      color: var(--ink-strong);
      white-space: nowrap;
      overflow: hidden;
      text-overflow: ellipsis;
    }

    .folder-count {
      font-family: var(--font-mono);
      font-size: 10px;
      letter-spacing: 0.06em;
      color: var(--tape-orange);
      white-space: nowrap;
      flex-shrink: 0;
    }
  }
}

/* 存储指标三栏 */
.metrics-grid {
  display: grid;
  grid-template-columns: repeat(3, minmax(0, 1fr));
  gap: 12px;
  margin-top: 12px;

  .metric-card {
    background: var(--housing-base);
    border: 1px solid var(--housing-hairline);
    border-radius: 4px;
    padding: 12px 14px;
    display: flex;
    flex-direction: column;
    gap: 4px;

    &.highlight {
      border-color: oklch(35% 0.03 38);
    }

    .metric-label {
      font-family: var(--font-mono);
      font-size: 10px;
      letter-spacing: 0.08em;
      color: var(--ink-soft);
    }

    .metric-value {
      font-family: var(--font-mono);
      font-size: 18px;
      font-weight: 700;
      color: var(--ink-strong);
    }

    .metric-sub {
      font-family: var(--font-mono);
      font-size: 10px;
      color: var(--tape-orange);
    }
  }
}

/* 硬件按钮 */
.hw-btn {
  background: var(--housing-elev);
  border: 1px solid var(--housing-hairline);
  color: var(--ink-mid);
  font-family: var(--font-mono);
  font-size: 11px;
  letter-spacing: 0.08em;
  padding: 6px 14px;
  border-radius: 4px;
  cursor: pointer;
  transition: all var(--motion-fast) var(--ease-out);

  &:hover:not(:disabled) {
    background: oklch(25% 0.008 55);
    border-color: var(--ink-mid);
    color: var(--ink-strong);
  }

  &:disabled {
    opacity: 0.4;
    cursor: not-allowed;
  }

  &.primary {
    background: var(--tape-orange);
    border-color: var(--tape-orange);
    color: var(--tape-orange-ink);
    font-weight: 600;

    &:hover:not(:disabled) {
      background: var(--tape-orange-bright);
    }
  }

  &.danger {
    color: var(--ink-soft);

    &:hover:not(:disabled) {
      border-color: oklch(50% 0.15 25);
      color: oklch(70% 0.18 25);
      background: oklch(20% 0.05 25 / 0.3);
    }
  }

  &.sub-btn {
    padding: 6px 16px;
  }
}

/* 输入框 */
.hw-input {
  background: var(--housing-base);
  border: 1px solid var(--housing-hairline);
  color: var(--ink-strong);
  font-family: var(--font-mono);
  font-size: 12px;
  padding: 8px 12px;
  border-radius: 4px;
  outline: none;
  width: 100%;
  box-sizing: border-box;
  transition: border-color var(--motion-fast) var(--ease-out);

  &::placeholder {
    color: var(--ink-faint);
  }

  &:focus {
    border-color: var(--tape-orange);
  }
}

/* 硬件开关 Switch */
.hw-switch {
  position: relative;
  display: inline-block;
  width: 38px;
  height: 20px;

  input {
    opacity: 0;
    width: 0;
    height: 0;

    &:checked + .slider {
      background-color: var(--tape-orange);

      &:before {
        transform: translateX(18px);
        background-color: var(--tape-orange-ink);
      }
    }
  }

  .slider {
    position: absolute;
    cursor: pointer;
    top: 0;
    left: 0;
    right: 0;
    bottom: 0;
    background-color: var(--housing-elev);
    border: 1px solid var(--housing-hairline);
    transition: all var(--motion-fast) var(--ease-out);
    border-radius: 12px;

    &:before {
      position: absolute;
      content: "";
      height: 14px;
      width: 14px;
      left: 2px;
      bottom: 2px;
      background-color: var(--ink-mid);
      transition: all var(--motion-fast) var(--ease-out);
      border-radius: 50%;
    }
  }
}

/* 状态徽标 */
.badges-group {
  display: flex;
  gap: 10px;
}

.tool-badge {
  display: inline-flex;
  align-items: center;
  gap: 6px;
  background: var(--housing-elev);
  border: 1px solid var(--housing-hairline);
  padding: 4px 10px;
  border-radius: 4px;
  font-family: var(--font-mono);
  font-size: 11px;
  color: var(--ink-soft);

  .badge-dot {
    width: 6px;
    height: 6px;
    border-radius: 50%;
    background: var(--ink-faint);
  }

  &.ready {
    border-color: oklch(35% 0.05 140);
    color: var(--ink-strong);

    .badge-dot {
      background: oklch(65% 0.18 140);
    }
  }
}

/* 快捷键表格 */
.shortcut-table {
  background: var(--housing-elev);
  border: 1px solid var(--housing-hairline);
  border-radius: 6px;
  margin-top: 14px;
  outline: none;

  .table-head {
    display: flex;
    padding: 10px 16px;
    border-bottom: 1px solid var(--housing-hairline);
    font-size: 10px;
    letter-spacing: 0.1em;
    color: var(--ink-faint);
  }

  .table-row {
    display: flex;
    align-items: center;
    padding: 10px 16px;
    border-bottom: 1px solid oklch(25% 0.006 55 / 0.4);

    &:last-of-type {
      border-bottom: none;
    }
  }

  .col-action {
    flex: 2;
    font-size: 13px;
    font-weight: 500;
    color: var(--ink-strong);
  }

  .col-key,
  .col-global {
    flex: 1.5;
  }

  .key-badge {
    display: inline-block;
    background: var(--housing-base);
    border: 1px solid var(--housing-hairline);
    padding: 4px 10px;
    border-radius: 4px;
    font-family: var(--font-mono);
    font-size: 11px;
    color: var(--ink-mid);
    cursor: pointer;
    min-width: 60px;
    text-align: center;
    transition: all var(--motion-fast) var(--ease-out);

    &:hover:not(.disabled) {
      border-color: var(--tape-orange);
      color: var(--ink-strong);
    }

    &.active {
      border-color: var(--tape-orange);
      background: var(--tape-orange-soft);
      color: var(--tape-orange);
      font-weight: 600;
    }

    &.disabled {
      opacity: 0.35;
      cursor: not-allowed;
    }
  }

  .shortcut-actions {
    padding: 12px 16px;
    border-top: 1px solid var(--housing-hairline);
    display: flex;
    justify-content: flex-end;
  }
}

/* 底部 */
.settings-footer {
  margin-top: 48px;
  display: flex;
  align-items: center;
  justify-content: center;
  gap: 12px;
  font-family: var(--font-mono);
  font-size: 11px;
  letter-spacing: 0.1em;
  color: var(--ink-faint);

  .brand {
    color: var(--ink-mid);
    font-weight: 600;
  }
}

@media (max-width: 640px) {
  .settings-page {
    padding: 12px 0 36px;
  }

  .settings-masthead {
    padding-bottom: 16px;
    margin-bottom: 24px;

    .masthead-title {
      font-size: 1.625rem;
    }
  }

  .settings-section {
    margin-top: 28px;
    padding-bottom: 22px;
  }

  .setting-block {
    padding: 14px;

    .block-top {
      flex-wrap: wrap;
      gap: 10px;
    }

    .block-title {
      flex-wrap: wrap;
      gap: 6px;
    }

    .block-actions {
      flex-wrap: wrap;
    }
  }

  .setting-row {
    flex-wrap: wrap;
    gap: 10px;

    .row-left {
      min-width: 0;
      flex: 1 1 200px;
    }
  }

  .badges-group {
    flex-wrap: wrap;
  }

  .metrics-grid {
    grid-template-columns: 1fr;
    gap: 8px;
  }

  .folders-list .folder-row {
    flex-wrap: wrap;
    gap: 8px;

    .folder-info {
      flex: 1 1 180px;
      margin-right: 0;
    }
  }

  .hw-input {
    font-size: 16px;
  }

  .settings-footer {
    flex-wrap: wrap;
    text-align: center;
    gap: 6px;
  }
}
</style>
