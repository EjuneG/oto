<template>
  <div class="settings-page" @click="clickOutside">
    <div class="settings-container">
      <!-- 顶部极简页头 -->
      <header class="settings-masthead">
        <h1 class="masthead-title">{{ $t('settings.settings') }}</h1>
        <p class="masthead-subtitle">{{ $t('settings.page.subtitle') }}</p>
      </header>

      <!-- ===================================================================
           01 · 外观与歌词
           =================================================================== -->
      <section class="settings-section">
        <div class="section-header">
          <span class="section-num">01</span>
          <h2 class="section-title">{{ $t('settings.page.sections.appearance') }}</h2>
        </div>

        <div class="settings-list">
          <div class="setting-row">
            <div class="row-left">
              <div class="row-title">{{ $t('settings.language') }}</div>
              <div class="row-desc">{{ $t('settings.page.appearance.languageDesc') }}</div>
            </div>
            <div class="row-right">
              <HwSelect v-model="lang" :options="langOptions" variant="sans" />
            </div>
          </div>

          <div class="setting-row">
            <div class="row-left">
              <div class="row-title">{{ $t('settings.lyricFontSize.text') }}</div>
              <div class="row-desc">{{ $t('settings.page.appearance.lyricSizeDesc') }}</div>
            </div>
            <div class="row-right">
              <HwSelect v-model="lyricFontSize" :options="lyricFontSizeOptions" variant="sans" />
            </div>
          </div>

          <div class="setting-row">
            <div class="row-left">
              <div class="row-title">{{ $t('settings.showLyricsTranslation') }}</div>
              <div class="row-desc">{{ $t('settings.page.appearance.translationDesc') }}</div>
            </div>
            <div class="row-right">
              <label class="hw-switch">
                <input v-model="showLyricsTranslation" type="checkbox" />
                <span class="slider"></span>
              </label>
            </div>
          </div>

          <div v-if="showLyricsTranslation" class="setting-row">
            <div class="row-left">
              <div class="row-title">{{ $t('settings.page.appearance.translationLangTitle') }}</div>
              <div class="row-desc">{{ $t('settings.page.appearance.translationLangDesc') }}</div>
            </div>
            <div class="row-right">
              <HwSelect
                v-model="lyricTranslationLang"
                :options="lyricTranslationLangOptions"
                variant="sans"
              />
            </div>
          </div>

          <div class="setting-row">
            <div class="row-left">
              <div class="row-title">{{ $t('settings.showLyricsTime') }}</div>
              <div class="row-desc">{{ $t('settings.page.appearance.timestampDesc') }}</div>
            </div>
            <div class="row-right">
              <label class="hw-switch">
                <input v-model="showLyricsTime" type="checkbox" />
                <span class="slider"></span>
              </label>
            </div>
          </div>
        </div>
      </section>

      <!-- ===================================================================
           02 · 本地音乐与存储
           =================================================================== -->
      <section class="settings-section">
        <div class="section-header">
          <span class="section-num">02</span>
          <h2 class="section-title">{{ $t('settings.page.sections.library') }}</h2>
        </div>

        <!-- 本地音乐文件夹 -->
        <div class="setting-panel">
          <div class="panel-head">
            <div class="panel-title-group">
              <span class="panel-title">{{ $t('settings.page.library.foldersTitle') }}</span>
              <span class="panel-meta mono-num">
                {{ $t('settings.page.library.indexedCount', { count: localStats.totalLocalTracks }) }}
              </span>
            </div>
            <div class="panel-actions">
              <button
                v-if="isTauri"
                type="button"
                class="hw-btn primary"
                :disabled="scanning"
                @click="pickAndAddFolder"
              >
                + {{ $t('settings.page.library.addFolder') }}
              </button>
              <button
                type="button"
                class="hw-btn"
                :disabled="scanning"
                @click="rescanAllFolders"
              >
                {{
                  scanning
                    ? $t('settings.page.library.scanning')
                    : $t('settings.page.library.rescan')
                }}
              </button>
            </div>
          </div>

          <!-- 已绑定目录列表 -->
          <div v-if="folders.length === 0" class="empty-hint">
            {{ $t('settings.page.library.emptyFolders') }}
          </div>
          <ul v-else class="item-list">
            <li
              v-for="folder in folders"
              :key="folder.path"
              class="item-row"
            >
              <div class="item-main">
                <span class="item-path mono-code" :title="folder.path">{{ folder.path }}</span>
                <span class="item-badge mono-num">
                  {{ $t('settings.page.library.trackCount', { count: folder.trackCount }) }}
                </span>
              </div>
              <button
                type="button"
                class="hw-btn ghost danger"
                @click="removeFolder(folder.path)"
              >
                {{ $t('settings.page.library.remove') }}
              </button>
            </li>
          </ul>

          <!-- 手动输入路径（桌面端默认收起，按需展开；非桌面端直接显示） -->
          <div class="inline-disclosure">
            <button
              v-if="isTauri"
              type="button"
              class="text-toggle"
              :aria-expanded="String(manualFolderOpen)"
              @click="manualFolderOpen = !manualFolderOpen"
            >
              <span>{{ $t('settings.page.library.manualPathToggle') }}</span>
              <svg
                class="chevron-sm"
                :class="{ open: manualFolderOpen }"
                viewBox="0 0 12 12"
                width="11"
                height="11"
                fill="none"
                aria-hidden="true"
              >
                <path
                  d="M2.75 4.5L6 7.75L9.25 4.5"
                  stroke="currentColor"
                  stroke-width="1.5"
                  stroke-linecap="round"
                  stroke-linejoin="round"
                />
              </svg>
            </button>

            <div v-if="!isTauri || manualFolderOpen" class="inline-input-row">
              <input
                v-model="manualPath"
                type="text"
                class="hw-input mono-code"
                :placeholder="$t('settings.page.library.manualPathPlaceholder')"
                @keydown.enter="addFolderByManualPath"
              />
              <button
                type="button"
                class="hw-btn"
                :disabled="!manualPath.trim() || scanning"
                @click="addFolderByManualPath"
              >
                {{ $t('settings.page.library.link') }}
              </button>
            </div>
          </div>
        </div>

        <!-- 扁平存储容量计量条（无嵌套卡片） -->
        <div class="storage-strip">
          <div class="storage-cell">
            <span class="storage-label">{{ $t('settings.page.library.storageLocal') }}</span>
            <div class="storage-nums mono-num">
              <span class="storage-size">{{ formatBytes(cacheStats.localBytes) }}</span>
              <span class="storage-count">
                {{ $t('settings.page.library.trackCount', { count: cacheStats.localCount }) }}
              </span>
            </div>
          </div>
          <div class="storage-cell">
            <span class="storage-label">{{ $t('settings.page.library.storageSaved') }}</span>
            <div class="storage-nums mono-num">
              <span class="storage-size">{{ formatBytes(cacheStats.libraryBytes) }}</span>
              <span class="storage-count">
                {{ $t('settings.page.library.trackCount', { count: cacheStats.libraryCount }) }}
              </span>
            </div>
          </div>
          <div class="storage-cell">
            <span class="storage-label">{{ $t('settings.page.library.storageCache') }}</span>
            <div class="storage-nums mono-num">
              <span class="storage-size">{{ formatBytes(cacheStats.cacheBytes) }}</span>
              <span class="storage-count">
                {{ $t('settings.page.library.trackCount', { count: cacheStats.cacheCount }) }}
              </span>
            </div>
          </div>
        </div>

        <!-- 缓存上限与清理 -->
        <div class="settings-list">
          <div class="setting-row">
            <div class="row-left">
              <div class="row-title">{{ $t('settings.cacheLimit.text') }}</div>
              <div class="row-desc">{{ $t('settings.page.library.cacheLimitDesc') }}</div>
            </div>
            <div class="row-right">
              <HwSelect v-model="cacheLimit" :options="cacheLimitOptions" variant="sans" />
            </div>
          </div>

          <div class="setting-row">
            <div class="row-left">
              <div class="row-title">{{ $t('settings.clearSongsCache') }}</div>
              <div class="row-desc">{{ $t('settings.page.library.clearCacheDesc') }}</div>
            </div>
            <div class="row-right">
              <button
                type="button"
                class="hw-btn"
                :disabled="cacheStats.cacheCount === 0 && cacheStats.cacheBytes === 0"
                @click="clearTempCache"
              >
                {{
                  cacheStats.cacheBytes > 0
                    ? $t('settings.page.library.clearCacheWithSize', {
                        size: formatBytes(cacheStats.cacheBytes),
                      })
                    : $t('settings.page.library.clearCacheBtn')
                }}
              </button>
            </div>
          </div>
        </div>
      </section>

      <!-- ===================================================================
           03 · 手机与局域网收听
           =================================================================== -->
      <section class="settings-section">
        <div class="section-header">
          <span class="section-num">03</span>
          <h2 class="section-title">{{ $t('settings.page.sections.mobile') }}</h2>
        </div>

        <div class="setting-row mobile-toggle-row" :class="{ 'no-border': !webHost.enabled && !webHost.error }">
          <div class="row-left">
            <div class="row-title-inline">
              <span class="row-title">{{ $t('settings.page.mobile.title') }}</span>
              <span
                class="status-pill"
                :class="{
                  ready: webHost.running,
                  warn: webHost.enabled && !webHost.running,
                }"
              >
                <span class="pill-dot"></span>
                <span>
                  {{
                    webHost.running
                      ? $t('settings.page.mobile.onlinePort', { port: webHost.port })
                      : webHost.enabled
                        ? $t('settings.page.mobile.error')
                        : $t('settings.page.mobile.disabled')
                  }}
                </span>
              </span>
            </div>
            <div class="row-desc">{{ $t('settings.page.mobile.desc') }}</div>
          </div>
          <div class="row-right">
            <label class="hw-switch">
              <input
                :checked="webHost.enabled"
                type="checkbox"
                @change="toggleWebHost($event.target.checked)"
              />
              <span class="slider"></span>
            </label>
          </div>
        </div>

        <!-- 开启或出错时才展开访问地址与端口操作 -->
        <div v-if="webHost.enabled || webHost.error" class="mobile-details">
          <div v-if="webHost.error" class="inline-alert">
            {{ webHost.error }}
          </div>

          <ul v-else-if="webHost.running && mobileAccessibleUrls.length > 0" class="item-list compact">
            <li
              v-for="url in mobileAccessibleUrls"
              :key="url"
              class="item-row"
            >
              <div class="item-main">
                <span class="item-path mono-code" :title="url">{{ url }}</span>
                <span class="item-tag">{{ formatUrlTag(url) }}</span>
              </div>
              <button
                type="button"
                class="hw-btn"
                @click="copyWebHostUrl(url)"
              >
                {{ $t('settings.page.mobile.copyUrl') }}
              </button>
            </li>
          </ul>

          <div class="mobile-meta-bar">
            <div class="mobile-meta-left">
              <span class="meta-kv">
                {{ $t('settings.page.mobile.portLabel') }}
                <code class="mono-num">{{ webHost.port }}</code>
              </span>
              <button
                v-if="!portEditorOpen"
                type="button"
                class="text-toggle"
                @click="openPortEditor"
              >
                {{ $t('settings.page.mobile.changePort') }}
              </button>
            </div>
            <button
              v-if="secondaryLocalUrl"
              type="button"
              class="text-toggle muted"
              @click="copyWebHostUrl(secondaryLocalUrl)"
            >
              {{ $t('settings.page.mobile.copyLocalUrl') }}
            </button>
          </div>

          <div v-if="portEditorOpen" class="inline-input-row port-editor">
            <input
              v-model.number="webHostPortInput"
              type="number"
              min="1024"
              max="65535"
              class="hw-input mono-num port-input"
              placeholder="18420"
              @keydown.enter="applyWebHostPort"
              @keydown.esc="cancelPortEditor"
            />
            <button type="button" class="hw-btn primary" @click="applyWebHostPort">
              {{ $t('settings.page.mobile.applyPort') }}
            </button>
            <button type="button" class="hw-btn" @click="cancelPortEditor">
              {{ $t('settings.page.mobile.cancel') }}
            </button>
          </div>
        </div>
      </section>

      <!-- ===================================================================
           04 · 键盘快捷键（默认折叠）
           =================================================================== -->
      <section class="settings-section collapsible-section">
        <button
          type="button"
          class="accordion-trigger"
          :aria-expanded="String(shortcutsOpen)"
          @click="toggleShortcutsSection"
        >
          <div class="accordion-left">
            <span class="section-num" :class="{ active: shortcutsOpen }">04</span>
            <span class="section-title">{{ $t('settings.page.sections.shortcuts') }}</span>
          </div>
          <div class="accordion-right">
            <span class="accordion-summary">{{ shortcutsSummary }}</span>
            <svg
              class="chevron"
              :class="{ open: shortcutsOpen }"
              viewBox="0 0 12 12"
              width="12"
              height="12"
              fill="none"
              aria-hidden="true"
            >
              <path
                d="M2.75 4.5L6 7.75L9.25 4.5"
                stroke="currentColor"
                stroke-width="1.6"
                stroke-linecap="round"
                stroke-linejoin="round"
              />
            </svg>
          </div>
        </button>

        <div v-if="shortcutsOpen" class="accordion-body">
          <div
            id="shortcut-table"
            class="shortcut-table"
            tabindex="0"
            @keydown="handleShortcutKeydown"
          >
            <div class="table-head">
              <div class="col col-action">{{ $t('settings.page.shortcuts.actionCol') }}</div>
              <div class="col col-key">{{ $t('settings.page.shortcuts.keyCol') }}</div>
            </div>

            <div
              v-for="shortcut in settings.shortcuts"
              :key="shortcut.id"
              class="table-row"
            >
              <div class="col col-action">{{ getShortcutLabel(shortcut) }}</div>
              <div class="col col-key">
                <button
                  type="button"
                  class="key-badge mono-code"
                  :class="{
                    active: shortcutInput.id === shortcut.id && shortcutInput.type === 'shortcut',
                  }"
                  @click.stop="readyToRecordShortcut(shortcut.id, 'shortcut')"
                >
                  {{
                    shortcutInput.id === shortcut.id && shortcutInput.type === 'shortcut'
                      ? recordedShortcutComputed !== ''
                        ? formatShortcut(recordedShortcutComputed)
                        : $t('settings.page.shortcuts.recordingHint')
                      : formatShortcut(shortcut.shortcut)
                  }}
                </button>
              </div>
            </div>

            <div class="shortcut-actions">
              <button type="button" class="hw-btn" @click="restoreDefaultShortcuts">
                {{ $t('settings.page.shortcuts.restoreDefaults') }}
              </button>
            </div>
          </div>
        </div>
      </section>

      <!-- ===================================================================
           05 · 高级设置（默认折叠：代理、云端母库、引擎诊断）
           =================================================================== -->
      <section class="settings-section collapsible-section">
        <button
          type="button"
          class="accordion-trigger"
          :aria-expanded="String(advancedOpen)"
          @click="advancedOpen = !advancedOpen"
        >
          <div class="accordion-left">
            <span class="section-num" :class="{ active: advancedOpen }">05</span>
            <span class="section-title">{{ $t('settings.page.sections.advanced') }}</span>
          </div>
          <div class="accordion-right">
            <span v-if="missingEngineTools.length > 0" class="status-pill warn">
              <span class="pill-dot"></span>
              <span>
                {{
                  $t('settings.page.advanced.summaryMissing', {
                    tools: missingEngineTools.join(' / '),
                  })
                }}
              </span>
            </span>
            <span v-else class="accordion-summary">
              {{ $t('settings.page.advanced.summaryReady') }}
            </span>
            <svg
              class="chevron"
              :class="{ open: advancedOpen }"
              viewBox="0 0 12 12"
              width="12"
              height="12"
              fill="none"
              aria-hidden="true"
            >
              <path
                d="M2.75 4.5L6 7.75L9.25 4.5"
                stroke="currentColor"
                stroke-width="1.6"
                stroke-linecap="round"
                stroke-linejoin="round"
              />
            </svg>
          </div>
        </button>

        <div v-if="advancedOpen" class="accordion-body advanced-body">
          <!-- 5.1 网络代理 -->
          <div class="advanced-group">
            <div class="group-head">
              <div class="row-title">{{ $t('settings.page.advanced.proxyTitle') }}</div>
              <div class="row-desc">{{ $t('settings.page.advanced.proxyDesc') }}</div>
            </div>
            <input
              v-model="unmProxyUri"
              type="text"
              class="hw-input mono-code"
              :placeholder="$t('settings.page.advanced.proxyPlaceholder')"
            />
          </div>

          <!-- 5.2 跨设备云端母库（Cloud Vault） -->
          <div class="advanced-group">
            <div class="group-head-row">
              <div class="group-head">
                <div class="row-title-inline">
                  <span class="row-title">{{ $t('settings.page.advanced.vaultTitle') }}</span>
                  <span class="status-pill" :class="{ ready: vault.snapshotExists }">
                    <span class="pill-dot"></span>
                    <span>
                      {{
                        vault.snapshotExists
                          ? $t('settings.page.advanced.vaultReady')
                          : $t('settings.page.advanced.vaultIdle')
                      }}
                    </span>
                  </span>
                </div>
                <div class="row-desc">{{ $t('settings.page.advanced.vaultDesc') }}</div>
              </div>
              <div class="panel-actions">
                <button
                  v-if="isTauri"
                  type="button"
                  class="hw-btn"
                  :disabled="vaultSyncing"
                  @click="pickVaultFolder"
                >
                  {{ $t('settings.page.advanced.vaultBrowse') }}
                </button>
                <button
                  type="button"
                  class="hw-btn primary"
                  :disabled="vaultSyncing"
                  @click="syncVaultNow"
                >
                  {{
                    vaultSyncing
                      ? $t('settings.page.advanced.vaultSyncing')
                      : $t('settings.page.advanced.vaultSync')
                  }}
                </button>
              </div>
            </div>

            <div class="inline-input-row">
              <input
                v-model="vaultDirInput"
                type="text"
                class="hw-input mono-code"
                :placeholder="$t('settings.page.advanced.vaultPlaceholder')"
                @keydown.enter="syncVaultNow"
              />
              <button
                type="button"
                class="hw-btn"
                :disabled="vaultSyncing"
                @click="applyVaultDir"
              >
                {{ $t('settings.page.advanced.vaultApplySync') }}
              </button>
            </div>

            <div class="setting-row vault-option-row">
              <div class="row-left">
                <div class="row-title">{{ $t('settings.page.advanced.vaultSyncAudioTitle') }}</div>
                <div class="row-desc">{{ $t('settings.page.advanced.vaultSyncAudioDesc') }}</div>
              </div>
              <div class="row-right">
                <label class="hw-switch">
                  <input
                    :checked="vault.syncAudio"
                    type="checkbox"
                    :disabled="vaultSyncing"
                    @change="toggleVaultSyncAudio($event.target.checked)"
                  />
                  <span class="slider"></span>
                </label>
              </div>
            </div>
          </div>

          <!-- 5.3 音频流引擎与依赖 -->
          <div class="advanced-group">
            <div class="group-head-row">
              <div class="group-head">
                <div class="row-title">{{ $t('settings.page.advanced.engineTitle') }}</div>
                <div class="row-desc">{{ $t('settings.page.advanced.engineDesc') }}</div>
              </div>
              <div class="badges-group">
                <div class="tool-badge mono-code" :class="{ ready: engineStatus.ytdlp.available }">
                  <span class="badge-dot"></span>
                  <span>
                    YT-DLP:
                    {{
                      engineStatus.ytdlp.available
                        ? engineStatus.ytdlp.version || $t('settings.page.advanced.toolReady')
                        : $t('settings.page.advanced.toolMissing')
                    }}
                  </span>
                </div>
                <div class="tool-badge mono-code" :class="{ ready: engineStatus.ffmpeg.available }">
                  <span class="badge-dot"></span>
                  <span>
                    FFMPEG:
                    {{
                      engineStatus.ffmpeg.available
                        ? engineStatus.ffmpeg.version || $t('settings.page.advanced.toolReady')
                        : $t('settings.page.advanced.toolMissing')
                    }}
                  </span>
                </div>
              </div>
            </div>

            <div class="sub-field">
              <label class="sub-label">{{ $t('settings.page.advanced.ytdlpPathTitle') }}</label>
              <div class="row-desc">{{ $t('settings.page.advanced.ytdlpPathDesc') }}</div>
              <input
                v-model="unmYtDlExe"
                type="text"
                class="hw-input mono-code"
                :placeholder="$t('settings.page.advanced.ytdlpPathPlaceholder')"
              />
            </div>
          </div>
        </div>
      </section>

      <!-- ===================================================================
           底部：关于与更新
           =================================================================== -->
      <footer class="settings-about">
        <div v-if="isTauri" class="about-bar">
          <div class="about-identity">
            <span class="about-brand">OTO</span>
            <span class="about-version mono-num">v{{ appUpdate.currentVersion }}</span>
            <span class="about-mode mono-code">{{ installModeBadge }}</span>
          </div>
          <div class="about-actions">
            <button
              type="button"
              class="hw-btn ghost"
              @click="openReleasePage(appUpdate.releaseUrl)"
            >
              {{ $t('settings.page.about.releases') }}
            </button>
            <button
              type="button"
              class="hw-btn"
              :disabled="checkingUpdate"
              @click="checkForUpdatesManual"
            >
              {{
                checkingUpdate
                  ? $t('settings.page.about.checking')
                  : $t('settings.page.about.checkUpdates')
              }}
            </button>
          </div>
        </div>

        <div
          v-if="isTauri && updateResult"
          class="update-result-card"
          :class="`status--${updateResult.status}`"
        >
          <div class="update-result-head">
            <span v-if="updateResult.status === 'available'">
              {{
                $t('settings.page.about.updateAvailable', {
                  current: updateResult.currentVersion,
                  latest: updateResult.latestVersion,
                })
              }}
            </span>
            <span v-else-if="updateResult.status === 'up_to_date'">
              {{ $t('settings.page.about.upToDate', { current: updateResult.currentVersion }) }}
            </span>
            <span v-else-if="updateResult.status === 'no_release'">
              {{ $t('settings.page.about.noRelease') }}
            </span>
            <span v-else>
              {{ $t('settings.page.about.checkFailed') }}
            </span>
          </div>

          <pre
            v-if="updateResult.status === 'available' && updateResult.notes"
            class="update-notes-preview"
          >{{ updateResult.notes }}</pre>

          <div
            v-if="updateResult.status === 'error' && updateResult.error"
            class="update-error-text mono-code"
          >
            {{ updateResult.error }}
          </div>

          <div v-if="updateResult.status === 'available'" class="update-result-actions">
            <button type="button" class="hw-btn primary" @click="openUpdateModal">
              {{
                updateResult.canAutoUpdate
                  ? $t('settings.page.about.updateAndRestart')
                  : $t('settings.page.about.viewDownload')
              }}
            </button>
          </div>
        </div>

        <div class="about-colophon mono-code">
          <span>OTO v{{ appUpdate.currentVersion }}</span>
          <span>·</span>
          <span>STUDIO CASSETTE</span>
          <span>·</span>
          <span>BY EJUNEG</span>
        </div>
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
      manualFolderOpen: false,
      portEditorOpen: false,
      shortcutsOpen: false,
      advancedOpen: false,
      engineLoaded: false,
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
        syncAudio: false,
        lastSyncMs: 0,
      },
      appUpdate: {
        currentVersion: '2.0.0',
        installMode: 'linux_external',
        canAutoUpdate: false,
        isDebugBuild: false,
        releaseUrl: 'https://github.com/EjuneG/oto/releases/latest',
        skippedVersion: '',
      },
      checkingUpdate: false,
      updateResult: null,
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
    installModeBadge() {
      const map = {
        windows_nsis: 'WINDOWS NSIS',
        linux_appimage: 'APPIMAGE',
        linux_external: 'LINUX DEB',
        macos_bundle: 'MACOS',
      };
      return map[this.appUpdate.installMode] || 'DESKTOP';
    },
    mobileAccessibleUrls() {
      const urls = this.webHost.urls || [];
      const remote = urls.filter(u => !u.includes('127.0.0.1'));
      return remote.length > 0 ? remote : urls;
    },
    secondaryLocalUrl() {
      const urls = this.webHost.urls || [];
      const hasRemote = urls.some(u => !u.includes('127.0.0.1'));
      if (!hasRemote) return '';
      return urls.find(u => u.includes('127.0.0.1')) || '';
    },
    missingEngineTools() {
      if (!this.isTauri || !this.engineLoaded) return [];
      const missing = [];
      if (!this.engineStatus.ytdlp.available) missing.push('yt-dlp');
      if (!this.engineStatus.ffmpeg.available) missing.push('ffmpeg');
      return missing;
    },
    shortcutsSummary() {
      const list = this.settings.shortcuts || [];
      const play = list.find(s => s.id === 'play');
      const next = list.find(s => s.id === 'next');
      const previewParts = [];
      if (play?.shortcut) previewParts.push(this.formatShortcut(play.shortcut));
      if (next?.shortcut) previewParts.push(this.formatShortcut(next.shortcut));
      const preview = previewParts.join(' / ');
      return this.$t('settings.page.shortcuts.summary', {
        count: list.length,
        preview: preview || 'Ctrl + P',
      });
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
        { value: 2048, label: this.$t('settings.page.library.cacheDefault') },
        { value: 5120, label: '5 GB' },
        { value: 10240, label: '10 GB' },
      ];
    },
    langOptions() {
      return [
        { value: 'zh-CN', label: '简体中文' },
        { value: 'en', label: 'English' },
        { value: 'zh-TW', label: '繁體中文' },
        { value: 'tr', label: 'Türkçe' },
      ];
    },
    lyricFontSizeOptions() {
      return [
        { value: 16, label: this.$t('settings.page.appearance.lyricSizeCompact') },
        { value: 22, label: this.$t('settings.page.appearance.lyricSizeRegular') },
        { value: 28, label: this.$t('settings.page.appearance.lyricSizeDefault') },
        { value: 36, label: this.$t('settings.page.appearance.lyricSizeLarge') },
      ];
    },
    lyricTranslationLangOptions() {
      return [
        { value: 'zh-CN', label: '简体中文' },
        { value: 'zh-TW', label: '繁體中文' },
        { value: 'en', label: 'English' },
        { value: 'ja', label: '日本語' },
        { value: 'ko', label: '한국어' },
        { value: 'fr', label: 'Français' },
        { value: 'de', label: 'Deutsch' },
        { value: 'es', label: 'Español' },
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
    lyricTranslationLang: {
      get() {
        return this.settings.lyricTranslationLang || 'zh-CN';
      },
      set(value) {
        this.$store.commit('updateSettings', {
          key: 'lyricTranslationLang',
          value: value || 'zh-CN',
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
      this.fetchAppUpdateInfo();
    },
    formatUrlTag(url) {
      if (url.includes('127.0.0.1')) return this.$t('settings.page.mobile.tagLocal');
      if (url.includes('://100.')) return this.$t('settings.page.mobile.tagTailscale');
      return this.$t('settings.page.mobile.tagWifi');
    },
    getShortcutLabel(shortcut) {
      const key = `settings.page.shortcuts.names.${shortcut.id}`;
      const translated = this.$t(key);
      return translated === key ? shortcut.name : translated;
    },
    toggleShortcutsSection() {
      this.shortcutsOpen = !this.shortcutsOpen;
      if (!this.shortcutsOpen) {
        this.exitRecordShortcut();
      }
    },
    openPortEditor() {
      this.webHostPortInput = this.webHost.port || 18420;
      this.portEditorOpen = true;
    },
    cancelPortEditor() {
      this.webHostPortInput = this.webHost.port || 18420;
      this.portEditorOpen = false;
    },
    async fetchAppUpdateInfo() {
      if (!this.isTauri) return;
      try {
        const info = await tauriInvoke('updater_get_info');
        if (info) {
          this.appUpdate = {
            currentVersion: info.currentVersion || '2.0.0',
            installMode: info.installMode || 'linux_external',
            canAutoUpdate: Boolean(info.canAutoUpdate),
            isDebugBuild: Boolean(info.isDebugBuild),
            releaseUrl:
              info.releasePageUrl ||
              'https://github.com/EjuneG/oto/releases/latest',
            skippedVersion: info.skippedVersion || '',
          };
        }
      } catch (e) {
        console.debug('updater_get_info error:', e);
      }
    },
    async checkForUpdatesManual() {
      if (!this.isTauri || this.checkingUpdate) return;
      this.checkingUpdate = true;
      try {
        const res = await tauriInvoke('updater_check');
        this.updateResult = res;
        if (res?.status === 'available') {
          this.showToast(
            this.$t('settings.page.toast.updateAvailable', {
              version: res.latestVersion,
            })
          );
        } else if (res?.status === 'up_to_date') {
          this.showToast(
            this.$t('settings.page.toast.upToDate', {
              version: res.currentVersion,
            })
          );
        } else if (res?.status === 'no_release') {
          this.showToast(this.$t('settings.page.toast.noRelease'));
        } else if (res?.error) {
          this.showToast(
            this.$t('settings.page.toast.updateFailed', { error: res.error })
          );
        }
      } catch (e) {
        this.updateResult = {
          status: 'error',
          available: false,
          error: e?.message || String(e),
        };
        this.showToast(
          this.$t('settings.page.toast.updateFailed', {
            error: e?.message || e,
          })
        );
      } finally {
        this.checkingUpdate = false;
      }
    },
    openUpdateModal() {
      if (!this.updateResult?.available) return;
      window.dispatchEvent(
        new CustomEvent('oto-open-update-modal', {
          detail: this.updateResult,
        })
      );
    },
    async openReleasePage(url) {
      const target = url || 'https://github.com/EjuneG/oto/releases/latest';
      try {
        await tauriInvoke('open_external_url', { url: target });
      } catch (e) {
        this.showToast(
          this.$t('settings.page.toast.openUrlFailed', {
            error: e?.message || e,
          })
        );
      }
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
            syncAudio: Boolean(res.syncAudio),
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
        this.showToast(
          this.$t('settings.page.toast.pickVaultFailed', {
            error: e?.message || e,
          })
        );
      }
    },
    async toggleVaultSyncAudio(enabled) {
      this.vault.syncAudio = Boolean(enabled);
      try {
        const res = await tauriInvoke('ipc_invoke', {
          channel: 'vault:config',
          args: [{ syncAudio: Boolean(enabled) }],
        });
        if (res) {
          this.vault.syncAudio = Boolean(res.syncAudio);
        }
      } catch (e) {
        console.debug('vault:config error:', e);
      }
    },
    async applyVaultDir() {
      const trimmed = (this.vaultDirInput || '').trim();
      if (!trimmed) {
        if (!this.vault.vaultDir) {
          this.showToast(this.$t('settings.page.toast.vaultNeedDir'));
          return;
        }
        try {
          await tauriInvoke('ipc_invoke', {
            channel: 'vault:config',
            args: [{ vaultDir: '' }],
          });
          this.vault.vaultDir = '';
          this.vault.snapshotExists = false;
          this.showToast(this.$t('settings.page.toast.vaultDisabled'));
          this.fetchVaultStatus();
        } catch (e) {
          this.showToast(
            this.$t('settings.page.toast.vaultError', {
              error: e?.message || e,
            })
          );
        }
        return;
      }
      await this.syncVaultNow();
    },
    async syncVaultNow() {
      const target = (this.vaultDirInput || this.vault.vaultDir || '').trim();
      if (!target) {
        this.showToast(this.$t('settings.page.toast.vaultNeedDir'));
        return;
      }
      this.vaultSyncing = true;
      try {
        const res = await tauriInvoke('ipc_invoke', {
          channel: 'vault:sync',
          args: [{ vaultDir: target, syncAudio: Boolean(this.vault.syncAudio) }],
        });
        if (res && res.ok) {
          const kb = Math.max(1, Math.round((res.manifestBytes || 0) / 1024));
          const toastMsg = res.syncAudio
            ? this.$t('settings.page.toast.vaultSynced', {
                playlists: res.playlistsSynced || 0,
                pushed: res.audioPushed || 0,
                pulled: res.audioPulled || 0,
              })
            : this.$t('settings.page.toast.vaultSyncedMeta', {
                playlists: res.playlistsSynced || 0,
                tracks: res.tracksSynced || 0,
                kb,
              });
          this.showToast(toastMsg);
          this.refreshLibraryStores();
          this.fetchCacheStats();
          this.fetchVaultStatus();
        }
      } catch (e) {
        this.showToast(
          this.$t('settings.page.toast.vaultError', {
            error: e?.message || e,
          })
        );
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
          if (!this.webHost.enabled) {
            this.portEditorOpen = false;
          }
          this.showToast(
            this.webHost.running
              ? this.$t('settings.page.toast.webHostActive', {
                  port: this.webHost.port,
                })
              : this.$t('settings.page.toast.webHostStopped')
          );
        }
      } catch (e) {
        this.showToast(
          this.$t('settings.page.toast.webHostError', {
            error: e?.message || e,
          })
        );
      }
    },
    async applyWebHostPort() {
      const port = Number(this.webHostPortInput);
      if (!Number.isFinite(port) || port < 1024 || port > 65535) {
        this.showToast(this.$t('settings.page.toast.portInvalid'));
        return;
      }
      await this.toggleWebHost(true);
      this.portEditorOpen = false;
    },
    async copyWebHostUrl(url) {
      try {
        await navigator.clipboard.writeText(url);
        this.showToast(this.$t('settings.page.toast.copied', { url }));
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
          this.engineLoaded = true;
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
        this.showToast(
          this.$t('settings.page.toast.pickFolderFailed', {
            error: e?.message || e,
          })
        );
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
          this.showToast(
            this.$t('settings.page.toast.folderLinked', {
              count: res.scanned,
            })
          );
          this.refreshLibraryStores();
          this.fetchCacheStats();
        } else {
          this.showToast(this.$t('settings.page.toast.folderLinkFailed'));
        }
      } catch (e) {
        this.showToast(
          this.$t('settings.page.toast.addFolderError', {
            error: e?.message || e,
          })
        );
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
          this.showToast(this.$t('settings.page.toast.folderUnlinked'));
          this.refreshLibraryStores();
          this.fetchCacheStats();
        }
      } catch (e) {
        this.showToast(
          this.$t('settings.page.toast.removeFolderError', {
            error: e?.message || e,
          })
        );
      }
    },
    async rescanAllFolders() {
      this.scanning = true;
      try {
        const res = await tauriInvoke('local_rescan');
        if (res && res.ok) {
          this.folders = res.folders || [];
          this.localStats.totalLocalTracks = res.totalLocalTracks || 0;
          this.showToast(
            this.$t('settings.page.toast.rescanDone', { count: res.scanned })
          );
          this.refreshLibraryStores();
          this.fetchCacheStats();
        }
      } catch (e) {
        this.showToast(
          this.$t('settings.page.toast.rescanError', {
            error: e?.message || e,
          })
        );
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
        this.showToast(this.$t('settings.page.toast.cacheCleared'));
        this.fetchCacheStats();
      } catch (e) {
        this.showToast(
          this.$t('settings.page.toast.cacheClearError', {
            error: e?.message || e,
          })
        );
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
      if (e.key === 'Escape') {
        this.exitRecordShortcut();
        return;
      }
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
      this.showToast(this.$t('settings.page.toast.shortcutUpdated'));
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
      this.showToast(this.$t('settings.page.toast.shortcutRestored'));
    },
  },
};
</script>

<style lang="scss" scoped>
.settings-page {
  display: flex;
  justify-content: center;
  padding: 20px 0 72px;
}

.settings-container {
  width: 100%;
  max-width: 720px;
}

.mono-num,
.mono-code {
  font-family: var(--font-mono);
  font-variant-numeric: tabular-nums;
}

/* 顶部极简抬头 */
.settings-masthead {
  padding-bottom: 20px;
  border-bottom: 1px solid var(--housing-hairline);
  margin-bottom: 28px;

  .masthead-title {
    font-family: var(--font-sans);
    font-size: 1.75rem;
    font-weight: 700;
    letter-spacing: -0.02em;
    color: var(--ink-strong);
    margin: 0 0 6px;
    line-height: 1.15;
  }

  .masthead-subtitle {
    font-family: var(--font-sans);
    font-size: 13.5px;
    color: var(--ink-soft);
    margin: 0;
    line-height: 1.45;
  }
}

/* 分区骨架 */
.settings-section {
  padding: 0 0 28px;
  margin-bottom: 28px;
  border-bottom: 1px solid var(--housing-hairline);

  &.collapsible-section {
    padding-bottom: 0;
    margin-bottom: 0;
  }
}

.section-header {
  display: flex;
  align-items: baseline;
  gap: 10px;
  margin-bottom: 16px;
}

.section-num {
  font-family: var(--font-mono);
  font-size: 12px;
  font-weight: 600;
  color: var(--ink-soft);
  letter-spacing: 0.06em;
  transition: color var(--motion-fast) var(--ease-out);

  &.active {
    color: var(--tape-orange);
  }
}

.section-title {
  font-family: var(--font-sans);
  font-size: 15px;
  font-weight: 600;
  color: var(--ink-strong);
  margin: 0;
  letter-spacing: -0.01em;
}

/* 单行设置（直接落在底板，零多余外盒） */
.settings-list {
  display: flex;
  flex-direction: column;
}

.setting-row {
  display: flex;
  justify-content: space-between;
  align-items: center;
  gap: 20px;
  padding: 13px 0;
  border-bottom: 1px solid oklch(26% 0.006 55 / 0.55);

  &:last-child,
  &.no-border {
    border-bottom: none;
  }

  &.mobile-toggle-row {
    padding-top: 4px;
    padding-bottom: 12px;
  }
}

.row-left {
  display: flex;
  flex-direction: column;
  gap: 3px;
  min-width: 0;
  flex: 1;
}

.row-right {
  flex-shrink: 0;
  display: flex;
  align-items: center;
}

.row-title-inline {
  display: flex;
  align-items: center;
  flex-wrap: wrap;
  gap: 10px;
}

.row-title {
  font-family: var(--font-sans);
  font-size: 14px;
  font-weight: 500;
  color: var(--ink-strong);
  line-height: 1.35;
}

.row-desc {
  font-family: var(--font-sans);
  font-size: 12.5px;
  color: var(--ink-soft);
  line-height: 1.45;
  max-width: 58ch;
}

/* 扁平模块面板（仅用于列表/复合项） */
.setting-panel {
  background: var(--housing-elev);
  border: 1px solid var(--housing-hairline);
  border-radius: 6px;
  padding: 16px 18px;
  margin-bottom: 16px;
}

.panel-head {
  display: flex;
  justify-content: space-between;
  align-items: center;
  gap: 12px;
  margin-bottom: 12px;
}

.panel-title-group {
  display: flex;
  align-items: baseline;
  flex-wrap: wrap;
  gap: 10px;
}

.panel-title {
  font-family: var(--font-sans);
  font-size: 14px;
  font-weight: 600;
  color: var(--ink-strong);
}

.panel-meta {
  font-size: 12px;
  color: var(--ink-mid);
}

.panel-actions {
  display: flex;
  align-items: center;
  gap: 8px;
  flex-shrink: 0;
}

/* 精简列表（文件夹 / 访问地址） */
.empty-hint {
  font-family: var(--font-sans);
  font-size: 13px;
  color: var(--ink-soft);
  padding: 14px 12px;
  border-radius: 4px;
  background: var(--housing-base);
  border: 1px dashed var(--housing-hairline);
  text-align: center;
}

.item-list {
  list-style: none;
  margin: 0;
  padding: 0;
  border: 1px solid var(--housing-hairline);
  border-radius: 5px;
  background: var(--housing-base);
  overflow: hidden;

  &.compact {
    margin-bottom: 10px;
  }
}

.item-row {
  display: flex;
  justify-content: space-between;
  align-items: center;
  gap: 12px;
  padding: 9px 12px;
  border-bottom: 1px solid oklch(26% 0.006 55 / 0.55);

  &:last-child {
    border-bottom: none;
  }
}

.item-main {
  display: flex;
  align-items: center;
  gap: 10px;
  min-width: 0;
  flex: 1;
}

.item-path {
  font-size: 12.5px;
  color: var(--ink-strong);
  white-space: nowrap;
  overflow: hidden;
  text-overflow: ellipsis;
}

.item-badge {
  font-size: 11.5px;
  color: var(--ink-soft);
  white-space: nowrap;
  flex-shrink: 0;
}

.item-tag {
  font-family: var(--font-sans);
  font-size: 11px;
  color: var(--ink-mid);
  background: var(--housing-elev);
  border: 1px solid var(--housing-hairline);
  border-radius: 3px;
  padding: 2px 7px;
  white-space: nowrap;
  flex-shrink: 0;
}

/* 内联展开区 */
.inline-disclosure {
  margin-top: 10px;
}

.text-toggle {
  display: inline-flex;
  align-items: center;
  gap: 5px;
  background: transparent;
  border: none;
  padding: 4px 2px;
  font-family: var(--font-sans);
  font-size: 12.5px;
  color: var(--ink-mid);
  cursor: pointer;
  transition: color var(--motion-fast) var(--ease-out);

  &:hover {
    color: var(--ink-strong);
  }

  &.muted {
    color: var(--ink-soft);

    &:hover {
      color: var(--ink-strong);
    }
  }
}

.chevron-sm {
  transition: transform var(--motion-fast) var(--ease-out);

  &.open {
    transform: rotate(180deg);
  }
}

.inline-input-row {
  display: flex;
  align-items: center;
  gap: 8px;
  margin-top: 8px;

  .hw-input {
    flex: 1;
  }
}

/* 扁平三栏存储容量计量条（替代嵌套卡片） */
.storage-strip {
  display: grid;
  grid-template-columns: repeat(3, minmax(0, 1fr));
  background: var(--housing-elev);
  border: 1px solid var(--housing-hairline);
  border-radius: 6px;
  margin-bottom: 8px;
  overflow: hidden;
}

.storage-cell {
  padding: 12px 16px;
  display: flex;
  flex-direction: column;
  gap: 4px;
  border-right: 1px solid var(--housing-hairline);

  &:last-child {
    border-right: none;
  }
}

.storage-label {
  font-family: var(--font-sans);
  font-size: 12px;
  color: var(--ink-soft);
}

.storage-nums {
  display: flex;
  align-items: baseline;
  justify-content: space-between;
  gap: 8px;
}

.storage-size {
  font-size: 15px;
  font-weight: 600;
  color: var(--ink-strong);
}

.storage-count {
  font-size: 11.5px;
  color: var(--ink-mid);
}

/* 手机与局域网详情区 */
.mobile-details {
  padding-top: 4px;
}

.inline-alert {
  font-family: var(--font-mono);
  font-size: 12px;
  color: var(--tape-orange-bright);
  background: var(--tape-orange-soft);
  border: 1px solid var(--tape-orange);
  border-radius: 5px;
  padding: 10px 12px;
  margin-bottom: 10px;
}

.mobile-meta-bar {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 12px;
  padding-top: 2px;
}

.mobile-meta-left {
  display: flex;
  align-items: center;
  gap: 12px;
}

.meta-kv {
  font-family: var(--font-sans);
  font-size: 12.5px;
  color: var(--ink-soft);

  code {
    margin-left: 4px;
    color: var(--ink-mid);
    font-size: 12px;
  }
}

.port-editor {
  .port-input {
    max-width: 140px;
  }
}

/* 折叠手风琴区块（04 快捷键 / 05 高级设置） */
.accordion-trigger {
  width: 100%;
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 16px;
  padding: 20px 0;
  background: transparent;
  border: none;
  cursor: pointer;
  text-align: left;
  transition: opacity var(--motion-fast) var(--ease-out);

  &:hover {
    .section-title {
      color: var(--ink-strong);
    }

    .chevron {
      color: var(--ink-strong);
    }
  }

  &:focus-visible {
    outline: 1px solid var(--tape-orange);
    outline-offset: 4px;
    border-radius: 4px;
  }
}

.accordion-left {
  display: flex;
  align-items: baseline;
  gap: 10px;
}

.accordion-right {
  display: flex;
  align-items: center;
  gap: 12px;
  min-width: 0;
}

.accordion-summary {
  font-family: var(--font-sans);
  font-size: 12.5px;
  color: var(--ink-soft);
  white-space: nowrap;
  overflow: hidden;
  text-overflow: ellipsis;
}

.chevron {
  flex-shrink: 0;
  color: var(--ink-soft);
  transition: transform var(--motion-fast) var(--ease-out),
    color var(--motion-fast) var(--ease-out);

  &.open {
    transform: rotate(180deg);
    color: var(--tape-orange);
  }
}

.accordion-body {
  padding-bottom: 24px;
}

/* 快捷键表 */
.shortcut-table {
  background: var(--housing-elev);
  border: 1px solid var(--housing-hairline);
  border-radius: 6px;
  outline: none;

  .table-head {
    display: flex;
    padding: 9px 16px;
    border-bottom: 1px solid var(--housing-hairline);
    font-family: var(--font-sans);
    font-size: 12px;
    font-weight: 500;
    color: var(--ink-soft);
  }

  .table-row {
    display: flex;
    align-items: center;
    padding: 9px 16px;
    border-bottom: 1px solid oklch(26% 0.006 55 / 0.5);

    &:last-of-type {
      border-bottom: none;
    }
  }

  .col-action {
    flex: 2;
    font-family: var(--font-sans);
    font-size: 13.5px;
    color: var(--ink-strong);
  }

  .col-key {
    flex: 1.2;
    display: flex;
    justify-content: flex-end;
  }

  .key-badge {
    display: inline-flex;
    align-items: center;
    justify-content: center;
    background: var(--housing-base);
    border: 1px solid var(--housing-hairline);
    padding: 5px 12px;
    border-radius: 4px;
    font-size: 12px;
    color: var(--ink-mid);
    cursor: pointer;
    min-width: 96px;
    transition: border-color var(--motion-fast) var(--ease-out),
      color var(--motion-fast) var(--ease-out),
      background-color var(--motion-fast) var(--ease-out);

    &:hover {
      border-color: var(--ink-mid);
      color: var(--ink-strong);
    }

    &.active {
      border-color: var(--tape-orange);
      background: var(--tape-orange-soft);
      color: var(--tape-orange-bright);
      font-weight: 600;
    }
  }

  .shortcut-actions {
    padding: 10px 16px;
    border-top: 1px solid var(--housing-hairline);
    display: flex;
    justify-content: flex-end;
  }
}

/* 高级设置内部子区 */
.advanced-body {
  display: flex;
  flex-direction: column;
  gap: 20px;
}

.advanced-group {
  display: flex;
  flex-direction: column;
  gap: 10px;
  padding-top: 18px;
  border-top: 1px solid oklch(26% 0.006 55 / 0.55);

  &:first-child {
    padding-top: 2px;
    border-top: none;
  }
}

.vault-option-row {
  padding: 6px 0 0;
  border-top: none;
}

.group-head-row {
  display: flex;
  justify-content: space-between;
  align-items: flex-start;
  gap: 16px;
}

.group-head {
  display: flex;
  flex-direction: column;
  gap: 3px;
  min-width: 0;
  flex: 1;
}

.sub-field {
  display: flex;
  flex-direction: column;
  gap: 6px;
  margin-top: 4px;
}

.sub-label {
  font-family: var(--font-sans);
  font-size: 13px;
  font-weight: 500;
  color: var(--ink-mid);
}

/* 状态胶囊 */
.status-pill {
  display: inline-flex;
  align-items: center;
  gap: 6px;
  padding: 2px 8px;
  border-radius: 4px;
  background: var(--housing-elev);
  border: 1px solid var(--housing-hairline);
  font-family: var(--font-sans);
  font-size: 11.5px;
  color: var(--ink-soft);
  white-space: nowrap;

  .pill-dot {
    width: 6px;
    height: 6px;
    border-radius: 50%;
    background: var(--ink-faint);
    flex-shrink: 0;
  }

  &.ready {
    border-color: oklch(38% 0.06 145);
    color: var(--ink-strong);

    .pill-dot {
      background: oklch(68% 0.16 145);
    }
  }

  &.warn {
    border-color: var(--tape-orange);
    background: var(--tape-orange-soft);
    color: var(--tape-orange-bright);

    .pill-dot {
      background: var(--tape-orange);
    }
  }
}

.badges-group {
  display: flex;
  flex-wrap: wrap;
  gap: 8px;
  flex-shrink: 0;
}

.tool-badge {
  display: inline-flex;
  align-items: center;
  gap: 6px;
  background: var(--housing-elev);
  border: 1px solid var(--housing-hairline);
  padding: 4px 10px;
  border-radius: 4px;
  font-size: 11.5px;
  color: var(--ink-soft);

  .badge-dot {
    width: 6px;
    height: 6px;
    border-radius: 50%;
    background: var(--ink-faint);
  }

  &.ready {
    border-color: oklch(38% 0.06 145);
    color: var(--ink-strong);

    .badge-dot {
      background: oklch(68% 0.16 145);
    }
  }
}

/* 通用按钮 */
.hw-btn {
  display: inline-flex;
  align-items: center;
  justify-content: center;
  gap: 6px;
  background: var(--housing-elev);
  border: 1px solid var(--housing-hairline);
  color: var(--ink-mid);
  font-family: var(--font-sans);
  font-size: 12.5px;
  font-weight: 500;
  padding: 6px 13px;
  border-radius: 4px;
  cursor: pointer;
  white-space: nowrap;
  transition: background-color var(--motion-fast) var(--ease-out),
    border-color var(--motion-fast) var(--ease-out),
    color var(--motion-fast) var(--ease-out);

  &:hover:not(:disabled) {
    background: oklch(26% 0.008 55);
    border-color: var(--ink-soft);
    color: var(--ink-strong);
  }

  &:focus-visible {
    outline: 1px solid var(--tape-orange);
    outline-offset: 2px;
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
      border-color: var(--tape-orange-bright);
    }
  }

  &.ghost {
    background: transparent;
    border-color: transparent;
    padding: 5px 10px;

    &:hover:not(:disabled) {
      background: var(--housing-elev);
      border-color: var(--housing-hairline);
    }
  }

  &.danger {
    color: var(--ink-soft);

    &:hover:not(:disabled) {
      border-color: oklch(50% 0.15 25);
      color: oklch(72% 0.17 25);
      background: oklch(22% 0.05 25 / 0.35);
    }
  }
}

/* 输入框 */
.hw-input {
  background: var(--housing-base);
  border: 1px solid var(--housing-hairline);
  color: var(--ink-strong);
  font-size: 12.5px;
  padding: 8px 11px;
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
      border-color: var(--tape-orange);

      &:before {
        transform: translateX(18px);
        background-color: var(--tape-orange-ink);
      }
    }

    &:focus-visible + .slider {
      outline: 1px solid var(--tape-orange);
      outline-offset: 2px;
    }
  }

  .slider {
    position: absolute;
    cursor: pointer;
    inset: 0;
    background-color: var(--housing-elev);
    border: 1px solid var(--housing-hairline);
    transition: background-color var(--motion-fast) var(--ease-out),
      border-color var(--motion-fast) var(--ease-out);
    border-radius: 12px;

    &:before {
      position: absolute;
      content: '';
      height: 14px;
      width: 14px;
      left: 2px;
      bottom: 2px;
      background-color: var(--ink-mid);
      transition: transform var(--motion-fast) var(--ease-out),
        background-color var(--motion-fast) var(--ease-out);
      border-radius: 50%;
    }
  }
}

/* 底部：关于与更新 */
.settings-about {
  margin-top: 24px;
  display: flex;
  flex-direction: column;
  gap: 14px;
}

.about-bar {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 16px;
  padding: 14px 16px;
  background: var(--housing-elev);
  border: 1px solid var(--housing-hairline);
  border-radius: 6px;
}

.about-identity {
  display: flex;
  align-items: center;
  flex-wrap: wrap;
  gap: 10px;
}

.about-brand {
  font-family: var(--font-sans);
  font-size: 14px;
  font-weight: 700;
  color: var(--ink-strong);
  letter-spacing: 0.04em;
}

.about-version {
  font-size: 12.5px;
  color: var(--ink-mid);
}

.about-mode {
  font-size: 10.5px;
  letter-spacing: 0.06em;
  color: var(--ink-soft);
  padding: 2px 6px;
  border-radius: 3px;
  background: var(--housing-base);
  border: 1px solid var(--housing-hairline);
}

.about-actions {
  display: flex;
  align-items: center;
  gap: 8px;
}

.update-result-card {
  border: 1px solid var(--housing-hairline);
  border-radius: 6px;
  background: var(--housing-elev);
  padding: 12px 14px;

  &.status--available {
    border-color: var(--tape-orange);
    background: var(--tape-orange-soft);
  }

  &.status--error {
    border-color: var(--tape-orange);
  }
}

.update-result-head {
  font-family: var(--font-sans);
  font-size: 13px;
  font-weight: 600;
  color: var(--ink-strong);
}

.update-notes-preview {
  margin: 10px 0 0;
  padding: 10px 12px;
  border-radius: 4px;
  background: var(--housing-base);
  border: 1px solid var(--housing-hairline);
  font-family: var(--font-sans);
  font-size: 12.5px;
  line-height: 1.55;
  color: var(--ink-strong);
  white-space: pre-wrap;
  word-break: break-word;
  max-height: 160px;
  overflow-y: auto;
}

.update-error-text {
  margin-top: 6px;
  font-size: 11.5px;
  color: var(--tape-orange-bright);
  word-break: break-word;
}

.update-result-actions {
  margin-top: 12px;
  display: flex;
  justify-content: flex-end;
}

.about-colophon {
  margin-top: 8px;
  display: flex;
  align-items: center;
  justify-content: center;
  gap: 10px;
  font-size: 11px;
  letter-spacing: 0.08em;
  color: var(--ink-faint);
}

@media (max-width: 640px) {
  .settings-page {
    padding: 12px 0 36px;
  }

  .settings-masthead {
    padding-bottom: 14px;
    margin-bottom: 20px;

    .masthead-title {
      font-size: 1.5rem;
    }
  }

  .settings-section {
    padding-bottom: 20px;
    margin-bottom: 20px;
  }

  .setting-row {
    flex-wrap: wrap;
    gap: 10px;

    .row-left {
      flex: 1 1 200px;
    }
  }

  .panel-head,
  .group-head-row,
  .about-bar {
    flex-wrap: wrap;
    gap: 10px;
  }

  .storage-strip {
    grid-template-columns: 1fr;
  }

  .storage-cell {
    border-right: none;
    border-bottom: 1px solid var(--housing-hairline);

    &:last-child {
      border-bottom: none;
    }
  }

  .item-row {
    flex-wrap: wrap;
    gap: 8px;
  }

  .accordion-trigger {
    padding: 16px 0;
  }

  .accordion-summary {
    display: none;
  }

  .hw-input {
    font-size: 16px;
  }

  .about-colophon {
    flex-wrap: wrap;
    gap: 6px;
  }
}
</style>
