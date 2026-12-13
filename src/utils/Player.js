import { getAlbum } from '@/api/album';
import { getArtist } from '@/api/artist';
import { getPlaylistDetail } from '@/api/playlist';
import { getLyric, getTrackDetail, scrobble } from '@/api/track';
import store from '@/store';
import { getTrackDetailSync } from '@/utils/db';
import { lyricParser } from '@/utils/lyrics';
import { isCreateMpris, isCreateTray } from '@/utils/platform';
import { Howl, Howler } from '@/utils/rustAudio';
import { isTauriEnv, tauriInvoke } from '@/tauriBridge';
import { resizeImage } from '@/utils/filters';
import shuffle from 'lodash/shuffle';

const PLAY_PAUSE_FADE_DURATION = 200;

const INDEX_IN_PLAY_NEXT = -1;

/**
 * @readonly
 * @enum {string}
 */
const UNPLAYABLE_CONDITION = {
  PLAY_NEXT_TRACK: 'playNextTrack',
  PLAY_PREV_TRACK: 'playPrevTrack',
  DO_NOTHING: 'doNothing',
};

// isTrackPlayable()（src/utils/common.js）算出的 reason → 用户可读的失败原因
const UNPLAYABLE_REASON_TEXT = {
  'VIP Only': 'VIP 歌曲，当前账号无法播放',
  付费专辑: '付费专辑，需购买后才能播放',
  无版权: '该歌曲无版权',
  已下架: '该歌曲已下架',
};

const electronAPI = window.electronAPI || null;
const delay = ms =>
  new Promise(resolve => {
    setTimeout(() => {
      resolve('');
    }, ms);
  });
const excludeSaveKeys = [
  '_playing',
  '_progress',
  '_buffering',
  '_replaceTrackNonce',
  '_lastReplaceId',
  '_lastReplaceAt',
  '_skipNextScrobble',
  '_unmChecked',
  '_unmAvailable',
  'createdBlobRecords',
  '_howler',
  '_persistence',
];

export const NON_PERSISTED_PLAYER_KEYS = new Set(excludeSaveKeys);
export const IPC_RELEVANT_PLAYER_KEYS = new Set([
  '_playing',
  '_enabled',
  '_repeatMode',
  '_shuffle',
  '_currentTrack',
]);

const SAVE_DEBOUNCE_MS = 600;
const PROGRESS_CHECKPOINT_MS = 20_000;
const VOLUME_MINI_THROTTLE_MS = 100;

const CANCELLED_SENTINEL = '__OTO_CANCELLED__';
let _preloadTimer = null;
let _preloadRunNonce = 0;

function setTitle(track) {
  document.title = track
    ? `${track.name} · ${track.ar[0].name} - Oto`
    : 'Oto';
  if (isCreateTray) {
    electronAPI?.send('updateTrayTooltip', document.title);
  }
  store.commit('updateTitle', document.title);
}

function setTrayLikeState(isLiked) {
  if (isCreateTray) {
    electronAPI?.send('updateTrayLikeState', isLiked);
  }
}

export default class Player {
  constructor() {
    // 播放器状态
    this._playing = false; // 是否正在播放中
    this._progress = 0; // 当前播放歌曲的进度
    this._buffering = false; // 是否正在解析/缓冲音源
    this._enabled = false; // 是否启用Player
    this._repeatMode = 'off'; // off | on | one
    this._shuffle = false; // true | false
    this._reversed = false;
    this._volume = 1; // 0 to 1
    this._volumeBeforeMuted = 1; // 用于保存静音前的音量

    // 播放信息
    this._list = []; // 播放列表
    this._current = 0; // 当前播放歌曲在播放列表里的index
    this._shuffledList = []; // 被随机打乱的播放列表，随机播放模式下会使用此播放列表
    this._shuffledCurrent = 0; // 当前播放歌曲在随机列表里面的index
    this._playlistSource = { type: 'album', id: 0 }; // 当前播放列表的信息
    this._currentTrack = {}; // 当前播放歌曲的详细信息
    this._playNextList = []; // 当这个list不为空时，会优先播放这个list的歌

    /**
     * The blob records for cleanup.
     *
     * @private
     * @type {string[]}
     */
    this.createdBlobRecords = [];

    // 用于解决异步竞态：每次 _replaceCurrentTrack 调用递增，
    // 旧的请求返回时发现 nonce 不匹配则丢弃结果
    this._replaceTrackNonce = 0;

    // howler (https://github.com/goldfire/howler.js)
    this._howler = null;
    Object.defineProperty(this, '_howler', {
      enumerable: false,
    });

    // 持久化调度器内部状态（不可枚举，标记 __v_skip 避免 Vue 响应式代理包装，不序列化进 localStorage）
    Object.defineProperty(this, '_persistence', {
      value: {
        __v_skip: true,
        saveDirty: false,
        saveTimer: null,
        ipcScheduled: false,
        volumeMiniTimer: null,
        lastProgressSaved: null,
        lastProgressSavedAt: Date.now(),
        lastPlayingSent: null,
        unloadBound: false,
      },
      enumerable: false,
      writable: true,
      configurable: true,
    });

    // init
    this._init();

    window.oto = { player: this };
    window.yesplaymusic = window.oto;
  }

  /**
   * 始终返回 Vuex 包装后的响应式 Player 代理（若已挂载）。
   * 绝不能先对原始 `this._xxx` 赋值再对 `store.state.player._xxx` 赋值：
   * 因为 `store.state.player` 的底层 target 就是原始 `this`，先改 `this._xxx`
   * 会让 Vue 3 的 `set` 拦截器读到 `oldValue === newValue`，从而静默吞掉响应式更新。
   */
  _self() {
    return store.state?.player instanceof Player ? store.state.player : this;
  }

  get repeatMode() {
    return this._repeatMode;
  }
  set repeatMode(mode) {
    if (!['off', 'on', 'one'].includes(mode)) {
      console.warn("repeatMode: invalid args, must be 'on' | 'off' | 'one'");
      return;
    }
    this._self()._repeatMode = mode;
  }
  get shuffle() {
    return this._shuffle;
  }
  set shuffle(shuffle) {
    if (shuffle !== true && shuffle !== false) {
      console.warn('shuffle: invalid args, must be Boolean');
      return;
    }
    const self = this._self();
    self._shuffle = shuffle;
    if (shuffle) {
      this._shuffleTheList();
    }
    // 同步当前歌曲在列表中的下标
    const idx = this.list.findIndex(
      tid => String(tid) === String(this.currentTrackID)
    );
    this.current = idx >= 0 ? idx : 0;
  }
  get reversed() {
    return this._reversed;
  }
  set reversed(reversed) {
    if (reversed !== true && reversed !== false) {
      console.warn('reversed: invalid args, must be Boolean');
      return;
    }
    console.log('changing reversed to:', reversed);
    this._self()._reversed = reversed;
  }
  get volume() {
    return this._volume;
  }
  set volume(volume) {
    this._self()._volume = volume;
    this._howler?.volume(volume);
    this._scheduleVolumeMiniSync();
  }
  get list() {
    return this.shuffle ? this._shuffledList : this._list;
  }
  set list(list) {
    this._self()._list = list;
  }
  get current() {
    return this.shuffle ? this._shuffledCurrent : this._current;
  }
  set current(current) {
    const self = this._self();
    if (this.shuffle) {
      self._shuffledCurrent = current;
    } else {
      self._current = current;
    }
  }
  get enabled() {
    return this._enabled;
  }
  get playing() {
    return this._playing;
  }
  get currentTrack() {
    return this._currentTrack;
  }
  get currentTrackID() {
    return this._currentTrack?.id ?? 0;
  }
  get playlistSource() {
    return this._playlistSource;
  }
  get playNextList() {
    return this._playNextList;
  }
  get currentTrackDuration() {
    const trackDuration = this._currentTrack.dt || 1000;
    let duration = ~~(trackDuration / 1000);
    return duration > 1 ? duration - 1 : duration;
  }
  get progress() {
    return this._progress;
  }
  set progress(value) {
    if (this._howler) {
      this._howler.seek(value);
      this._self()._progress = value;
      if (isCreateMpris) {
        electronAPI?.send('seeked', this._howler.seek());
      }
    }
  }
  get isCurrentTrackLiked() {
    return store.state.liked.songs.includes(this.currentTrack.id);
  }

  _init() {
    this._loadSelfFromLocalStorage();
    this._buffering = false;
    this._howler?.volume(this.volume);
    this._initMediaSession();

    if (this._list?.length > 0) {
      getTrackDetail(this._list.join(',')).catch(() => {});
    }

    if (this._enabled && this._currentTrack?.id && this._currentTrack?.name) {
      // 恢复当前播放歌曲。恢复失败（如 VIP 过期后歌曲不可播）时只提示，
      // 不能自动跳去播下一首——那等于一打开 app 就自己开始放歌
      this._replaceCurrentTrack(
        this.currentTrackID,
        false,
        UNPLAYABLE_CONDITION.DO_NOTHING
      ).then(() => {
        const savedTime = Number(
          localStorage.getItem('playerCurrentTrackTime') ?? 0
        );
        if (Number.isFinite(savedTime) && savedTime > 0) {
          this._howler?.seek(savedTime);
        }
      }); // update audio source and init howler
    }

    this._setIntervals();

    if (typeof window !== 'undefined' && !this._persistence.unloadBound) {
      this._persistence.unloadBound = true;
      const flush = () => this.flushLocalStorage(true);
      window.addEventListener('beforeunload', flush);
      window.addEventListener('pagehide', flush);
      if (typeof document !== 'undefined') {
        document.addEventListener('visibilitychange', () => {
          if (document.visibilityState === 'hidden') {
            this.flushLocalStorage(true);
          }
        });
      }
    }

    // iOS PWA / Web Host: resync real <audio> state & lock-screen metadata when returning to foreground
    if (!isTauriEnv() && typeof document !== 'undefined') {
      const syncWebPlaybackState = () => {
        if (document.visibilityState === 'hidden') return;
        const actuallyPlaying = Boolean(this._howler?.playing());
        if (actuallyPlaying !== this._playing) {
          this._setPlaying(actuallyPlaying);
        }
        if (this._currentTrack?.name) {
          this._updateMediaSessionMetaData(this._currentTrack);
        }
        this._updateMediaSessionPositionState();
      };
      document.addEventListener('visibilitychange', syncWebPlaybackState);
      window.addEventListener('pageshow', syncWebPlaybackState);
    }
  }
  _setPlaying(isPlaying) {
    const unchanged =
      this._playing === isPlaying &&
      this._persistence.lastPlayingSent === isPlaying;
    this._self()._playing = isPlaying;
    this._persistence.lastPlayingSent = isPlaying;
    if (typeof navigator !== 'undefined' && 'mediaSession' in navigator) {
      try {
        navigator.mediaSession.playbackState = isPlaying ? 'playing' : 'paused';
      } catch {}
    }
    if (isCreateTray) {
      electronAPI?.send('updateTrayPlayState', this._playing);
    }
    if (!unchanged) {
      this._sendMiniState();
    }
  }
  _setIntervals() {
    // 同步播放进度
    setInterval(() => {
      if (this._howler === null) return;
      const progress = this._howler.seek();
      // seek() 在 Howl 未加载时会返回 Howl 实例而非数字，需过滤
      if (typeof progress !== 'number') return;
      const progressChanged = progress !== this._progress;
      // 暂停且进度未变化时跳过多余的响应式写入、localStorage 与 IPC 广播
      if (!this._playing && !progressChanged) return;
      if (progressChanged) {
        // 通过 store.state.player 赋值，触发 Vue 3 响应式更新
        store.state.player._progress = progress;
      }
      // 播放中按检查点（>=20s）低频落盘进度；暂停与退页时同步 flush
      if (this._playing) {
        this._saveProgressToLocalStorage(progress, false);
      }
      if (isCreateMpris) {
        electronAPI?.send('playerCurrentTrackTime', progress);
      }
      this._sendMiniState();
    }, 1000);
  }
  /**
   * Snapshot for the mini player ("The Deck"). Deliberately NOT gated on
   * isCreateMpris/isCreateTray — those gates are why the existing state feed
   * is Linux-only, and the widget ships on Windows too.
   * See .impeccable/mini-player-brief.md Part II §1.
   */
  _sendMiniState() {
    if (process.env.IS_ELECTRON !== true || !isTauriEnv()) return;
    const track = this._currentTrack;
    const hasTrack = !!(track && track.id && track.name);
    const artists = hasTrack ? track.ar ?? track.artists ?? [] : [];

    electronAPI?.send('mini:player-state', {
      playing: this._playing,
      enabled: this._enabled,
      progress: this._progress,
      duration: hasTrack ? this.currentTrackDuration : 0,
      isLiked: hasTrack ? store.state.liked.songs.includes(track.id) : false,
      repeatMode: this._repeatMode,
      shuffle: this._shuffle,
      volume: this._volume,
      track: hasTrack
        ? {
            id: track.id,
            name: track.name,
            artists: artists
              .map(a => a.name)
              .filter(Boolean)
              .join(' / '),
            album: track.al?.name ?? track.album?.name ?? '',
            picUrl: track.al?.picUrl ?? track.album?.picUrl ?? '',
          }
        : null,
    });
  }
  /**
   * Full parsed lyric for the mini player's lyric strip, sent once per track.
   * getLyric() is Dexie-cached, so repeat sends for the same track are cheap.
   * The id tags the payload so a slow fetch can't label a later track.
   */
  async _sendMiniLyrics(track) {
    if (process.env.IS_ELECTRON !== true || !isTauriEnv()) return;
    if (!track?.id) return;
    const id = track.id;
    let lines = [];
    try {
      const data = await getLyric(id);
      lines = lyricParser(data)
        .lyric.filter(l => l.time >= 0)
        .map(l => ({
          time: l.time,
          content: l.content,
        }));
    } catch {
      lines = [];
    }
    if (this._currentTrack?.id !== id) return;
    electronAPI?.send('mini:lyrics', { id, lines });
  }
  _getNextTrack() {
    const next = this._reversed ? this.current - 1 : this.current + 1;

    if (this._playNextList.length > 0) {
      let trackID = this._playNextList[0];
      return [trackID, INDEX_IN_PLAY_NEXT];
    }

    // 循环模式开启，则重新播放当前模式下的相对的下一首
    if (this.repeatMode === 'on') {
      if (this._reversed && this.current === 0) {
        // 倒序模式，当前歌曲是第一首，则重新播放列表最后一首
        return [this.list[this.list.length - 1], this.list.length - 1];
      } else if (this.list.length === this.current + 1) {
        // 正序模式，当前歌曲是最后一首，则重新播放第一首
        return [this.list[0], 0];
      }
    }

    // 返回 [trackID, index]
    return [this.list[next], next];
  }
  _getPrevTrack() {
    const next = this._reversed ? this.current + 1 : this.current - 1;

    // 循环模式开启，则重新播放当前模式下的相对的下一首
    if (this.repeatMode === 'on') {
      if (this._reversed && this.current === 0) {
        // 倒序模式，当前歌曲是最后一首，则重新播放列表第一首
        return [this.list[0], 0];
      } else if (this.list.length === this.current + 1) {
        // 正序模式，当前歌曲是第一首，则重新播放列表最后一首
        return [this.list[this.list.length - 1], this.list.length - 1];
      }
    }

    // 返回 [trackID, index]
    return [this.list[next], next];
  }
  async _shuffleTheList(firstTrackID = this.currentTrackID) {
    let list = this._list.filter(tid => tid !== firstTrackID);
    if (firstTrackID === 'first') list = this._list;
    const shuffled = shuffle(list);
    if (firstTrackID !== 'first') shuffled.unshift(firstTrackID);
    this._self()._shuffledList = shuffled;
  }
  async _scrobble(track, time, completed = false) {
    if (!track || !track.id) return;
    console.debug(
      `[debug][Player.js] scrobble track 👉 ${track.name} by ${track.ar?.[0]?.name} 👉 time:${time} completed: ${completed}`
    );
    const trackDuration = ~~(track.dt / 1000);
    time = completed ? trackDuration : ~~time;
    const isPlaylistSource =
      this.playlistSource?.type === 'playlist' ||
      this.playlistSource?.type === 'liked';
    scrobble({
      id: track.id,
      sourceid: completed && isPlaylistSource ? this.playlistSource.id : 0,
      time,
    }).catch(() => {});
  }
  _playAudioSource(source, autoplay = true) {
    Howler.unload(autoplay);
    // 切换音源时立即重置进度，通过 store 触发 Vue 响应式
    this._self()._progress = 0;
    this._persistence.lastProgressSavedAt = Date.now();
    this._howler = new Howl({
      src: [source],
      volume: this.volume,
      html5: true,
      preload: true,
      format: ['mp3', 'flac'],
      onend: () => {
        this._self()._nextTrackCallback();
      },
    });
    this._howler.on('play', () => {
      this._self()._enabled = true;
      this._setPlaying(true);
      if (this._currentTrack?.name) {
        setTitle(this._currentTrack);
      }
      this._updateMediaSessionPositionState();
    });
    this._howler.on('pause', () => {
      this._setPlaying(false);
      this._updateMediaSessionPositionState();
    });
    this._howler.on('load', durationSec => {
      if (
        typeof durationSec === 'number' &&
        Number.isFinite(durationSec) &&
        durationSec > 0 &&
        (!this._currentTrack?.dt || this._currentTrack.dt <= 0)
      ) {
        const ms = Math.round(durationSec * 1000);
        const self = this._self();
        if (self._currentTrack) self._currentTrack.dt = ms;
        if (this._currentTrack) this._currentTrack.dt = ms;
      }
      this._updateMediaSessionPositionState();
    });
    this._howler.on('playblocked', () => {
      // iOS audio session interruption / temporary network drop:
      // keep _howler & <audio>.src armed so Control Center or a tap resumes cleanly.
      this._setPlaying(false);
      this._updateMediaSessionPositionState();
    });
    this._howler.on('playerror', (_, errCode) => {
      console.error(`[Player] Howler playerror code: ${errCode}`);
      store.dispatch('showToast', `播放失败，尝试下一首`);
      this._self().playNextTrack();
    });
    this._howler.on('loaderror', (_, errCode) => {
      console.error(`[Player] Howler loaderror:`, errCode);
      Howler.unload();
      this._howler = null;
      this._setPlaying(false);
      store.dispatch(
        'showToast',
        `无法播放「${this._currentTrack?.name || '当前曲目'}」`
      );
    });
    if (autoplay) {
      this._self().play();
      if (this._currentTrack.name) {
        setTitle(this._currentTrack);
      }
      setTrayLikeState(store.state.liked.songs.includes(this.currentTrack.id));
    }
    this.setOutputDevice();
  }
  _getAudioSourceBlobURL(data) {
    // Create a new object URL.
    const source = URL.createObjectURL(new Blob([data]));

    // Clean up the previous object URLs since we've created a new one.
    // Revoke object URLs can release the memory taken by a Blob,
    // which occupied a large proportion of memory.
    for (const url in this.createdBlobRecords) {
      URL.revokeObjectURL(url);
    }

    // Then, we replace the createBlobRecords with new one with
    // our newly created object URL.
    this.createdBlobRecords = [source];

    return source;
  }
  _getAudioSourceFromCache(id) {
    return getTrackSource(id).then(t => {
      if (!t) return null;
      return this._getAudioSourceBlobURL(t.source);
    });
  }
  _getAudioSourceFromNetease() {
    return Promise.resolve(null);
  }
  async _getAudioSourceFromUnblockMusic(track) {
    console.debug(`[debug][Player.js] _getAudioSourceFromUnblockMusic`);

    if (
      process.env.IS_ELECTRON !== true ||
      store.state.settings.enableUnblockNeteaseMusic === false
    ) {
      return null;
    }

    // Check UNM native module availability (once per session)
    if (this._unmChecked !== true) {
      this._unmChecked = true;
      try {
        const status = await electronAPI.invoke('unm-status');
        this._unmAvailable = status?.available === true;
        if (!this._unmAvailable) {
          store.dispatch(
            'showToast',
            'UnblockNeteaseMusic 模块加载失败，灰色歌曲解锁功能暂不可用'
          );
        }
      } catch {
        this._unmAvailable = false;
      }
    }
    if (!this._unmAvailable) return null;

    // 只对当前要播的歌提示（_cacheNextTrack 预取下一首也走这里，不该打扰）。
    // 同时停掉还在响的上一首：UNM 搜索要十几秒，不停就是
    // 「播放栏显示新歌、实际在放旧歌」的错位状态
    if (track.id === this.currentTrackID) {
      store.dispatch(
        'showToast',
        `「${track.name}」网易云无音源，正在搜索第三方音源…`
      );
      Howler.unload();
      this._howler = null;
      this._setPlaying(false);
    }

    /**
     *
     * @param {string=} searchMode
     * @returns {import("@unblockneteasemusic/rust-napi").SearchMode}
     */
    const determineSearchMode = searchMode => {
      /**
       * FastFirst = 0
       * OrderFirst = 1
       */
      switch (searchMode) {
        case 'fast-first':
          return 0;
        case 'order-first':
          return 1;
        default:
          return 0;
      }
    };

    // UNM 自身没有超时：网络不通时 yt-dlp 会长时间重试，promise 一直不返回，
    // 用户只会看到「正在搜索」然后再无下文。45 秒没结果就按失败处理
    const retrieveSongInfo = await Promise.race([
      electronAPI.invoke(
        'unblock-music',
        store.state.settings.unmSource,
        track,
        {
          enableFlac: store.state.settings.unmEnableFlac || null,
          proxyUri: store.state.settings.unmProxyUri || null,
          searchMode: determineSearchMode(store.state.settings.unmSearchMode),
          config: {
            'joox:cookie': store.state.settings.unmJooxCookie || null,
            'qq:cookie': store.state.settings.unmQQCookie || null,
            'ytdl:exe': store.state.settings.unmYtDlExe || null,
          },
        }
      ),
      delay(45000).then(() => null),
    ]);

    if (store.state.settings.automaticallyCacheSongs && retrieveSongInfo?.url) {
      // 对于来自 bilibili 的音源
      // retrieveSongInfo.url 是音频数据的base64编码
      // 其他音源为实际url
      const url =
        retrieveSongInfo.source === 'bilibili'
          ? `data:application/octet-stream;base64,${retrieveSongInfo.url}`
          : retrieveSongInfo.url;
      cacheTrackSource(track, url, 128000, `unm:${retrieveSongInfo.source}`);
    }

    if (!retrieveSongInfo) {
      return null;
    }

    if (retrieveSongInfo.source !== 'bilibili') {
      return retrieveSongInfo.url;
    }

    const buffer = base642Buffer(retrieveSongInfo.url);
    return this._getAudioSourceBlobURL(buffer);
  }
  async _getAudioSource(track, preload = false) {
    if (!track || !track.id) return null;
    const isCurrent = !preload && track.id === this.currentTrackID;
    if (isCurrent) {
      this._self()._buffering = true;
    }
    try {
      const res = await tauriInvoke('resolve_track_audio', {
        track: {
          id: String(track.id),
          name: track.name || 'Untitled',
          dt: Number(track.dt || 0),
          artists: (track.ar || track.artists || []).map(a => ({
            id: String(a.id ?? ''),
            name: a.name || '',
          })),
          album: track.al
            ? {
                id: String(track.al.id ?? ''),
                name: track.al.name || '',
                picUrl: track.al.picUrl || '',
              }
            : null,
          sourceUrl: track.sourceUrl || null,
          sourceType: track.sourceType || null,
        },
        proxyUri: store.state.settings?.unmProxyUri || null,
        ytDlpExe: store.state.settings?.unmYtDlExe || null,
        preload,
      });
      if (isCurrent) {
        this._self()._buffering = false;
      }
      if (res && (res.path || res.streamUrl)) {
        if (res.durationMs && res.durationMs > 0 && isCurrent) {
          const self = this._self();
          if (self._currentTrack) {
            self._currentTrack.dt = res.durationMs;
          }
          this._currentTrack.dt = res.durationMs;
        }
        if (!isTauriEnv()) {
          return (
            res.streamUrl ||
            `/__oto/audio/${encodeURIComponent(String(track.id))}`
          );
        }
        return res.path;
      }
      return null;
    } catch (err) {
      if (isCurrent) {
        this._self()._buffering = false;
      }
      const errMsg =
        typeof err === 'string' ? err : err?.message || String(err || '');
      if (errMsg.startsWith('CANCELLED:')) {
        return CANCELLED_SENTINEL;
      }
      console.error('[Player] resolve_track_audio error:', err);
      return null;
    }
  }
  _replaceCurrentTrack(
    id,
    autoplay = true,
    ifUnplayableThen = UNPLAYABLE_CONDITION.PLAY_NEXT_TRACK
  ) {
    const now = Date.now();
    if (
      autoplay &&
      this._lastReplaceId === id &&
      now - (this._lastReplaceAt || 0) < 600
    ) {
      return Promise.resolve(true);
    }
    this._lastReplaceId = id;
    this._lastReplaceAt = now;

    if (autoplay && this._currentTrack.name && !this._skipNextScrobble) {
      this._scrobble(this.currentTrack, this._howler?.seek());
    }
    this._skipNextScrobble = false;
    const nonce = ++this._replaceTrackNonce;
    if (_preloadTimer) {
      clearTimeout(_preloadTimer);
      _preloadTimer = null;
    }

    // iOS PWA / Web Host mode: synchronously switch <audio>.src and call .play()
    // inside the exact same event loop tick as `ended` / `nexttrack` / `previoustrack`
    // so iOS WebKit never drops the background MediaPlayback assertion or suspends the PWA.
    const isWebAutoplay = !isTauriEnv() && autoplay;
    if (isWebAutoplay) {
      const syncTrack = getTrackDetailSync(id);
      const self = this._self();
      if (syncTrack) {
        const track = { ...syncTrack };
        self._currentTrack = track;
        self._enabled = true;
        this._updateMediaSessionMetaData(track);
      } else {
        self._currentTrack = {
          ...(this._currentTrack || {}),
          id,
          name: '',
        };
        self._enabled = true;
      }
      const immediateStreamUrl = `/__oto/audio/${encodeURIComponent(
        String(id)
      )}`;
      this._playAudioSource(immediateStreamUrl, true);
    }

    return getTrackDetail(id)
      .then(data => {
        if (nonce !== this._replaceTrackNonce) return; // 已有更新的请求，丢弃
        const rawTrack = data?.songs?.[0] || getTrackDetailSync(id);
        if (!rawTrack) {
          if (isWebAutoplay) {
            Howler.unload();
            this._howler = null;
            this._setPlaying(false);
          }
          store.dispatch('showToast', `未找到歌曲信息`);
          return;
        }
        // 使用浅拷贝创建新引用，并仅通过响应式代理赋值（禁止先对原始 this._currentTrack 赋值）
        const track = { ...rawTrack };
        const self = this._self();
        self._currentTrack = track;
        self._enabled = true;
        this._updateMediaSessionMetaData(track);
        if (isWebAutoplay) {
          if (track.name) {
            setTitle(track);
          }
          // Audio is already loading/playing via `/__oto/audio/<id>`; resolve in background
          // to sync durationMs, recover if `/__oto/audio/<id>` raced before DB upsert, and
          // then preload upcoming tracks without competing against the active song.
          this._getAudioSource(track, false)
            .then(source => {
              if (nonce !== this._replaceTrackNonce) return;
              if (source === CANCELLED_SENTINEL) return;
              if (
                source &&
                this._howler === null &&
                track.id === this.currentTrackID
              ) {
                this._playAudioSource(source, autoplay);
              }
              if (source) {
                this._cacheNextTrack(200);
              }
            })
            .catch(() => {});
          return true;
        }
        return this._replaceCurrentTrackAudio(
          track,
          autoplay,
          true,
          ifUnplayableThen
        );
      })
      .catch(err => {
        console.error(`[Player] _replaceCurrentTrack(${id}) failed:`, err);
        if (!isWebAutoplay) {
          store.dispatch('showToast', `加载歌曲失败，请重试`);
        }
      });
  }
  /**
   * @returns 是否成功加载音频，并使用加载完成的音频替换了howler实例
   */
  _replaceCurrentTrackAudio(
    track,
    autoplay,
    isCacheNextTrack,
    ifUnplayableThen = UNPLAYABLE_CONDITION.PLAY_NEXT_TRACK,
    retryCount = 0
  ) {
    return this._getAudioSource(track)
      .then(source => {
        if (source === CANCELLED_SENTINEL) {
          return false;
        }
        if (source) {
          let replaced = false;
          if (track.id === this.currentTrackID) {
            this._playAudioSource(source, autoplay);
            replaced = true;
          }
          if (isCacheNextTrack) {
            const isStreaming =
              typeof source === 'string' && source.startsWith('otostream://');
            this._cacheNextTrack(isStreaming ? 1200 : 200);
          }
          return replaced;
        } else {
          // 迟到的失败（如 UNM 搜索很慢）不该打断用户已经切走的播放
          if (track.id !== this.currentTrackID) return false;
          const reason = UNPLAYABLE_REASON_TEXT[track.reason];
          store.dispatch(
            'showToast',
            reason
              ? `无法播放「${track.name}」：${reason}`
              : `无法播放「${track.name}」`
          );
          // 停掉还在响的上一首。取音源失败时旧 Howler 不会被替换，
          // 不停就会出现「播放栏显示新歌、实际在放旧歌」的错位状态
          Howler.unload();
          this._howler = null;
          this._setPlaying(false);
          switch (ifUnplayableThen) {
            case UNPLAYABLE_CONDITION.PLAY_NEXT_TRACK:
              this.playNextTrack();
              break;
            case UNPLAYABLE_CONDITION.PLAY_PREV_TRACK:
              this.playPrevTrack();
              break;
            case UNPLAYABLE_CONDITION.DO_NOTHING:
              break;
            default:
              store.dispatch(
                'showToast',
                `undefined Unplayable condition: ${ifUnplayableThen}`
              );
              break;
          }
          return false;
        }
      })
      .catch(err => {
        const isTimeout =
          err.code === 'ECONNABORTED' ||
          (err.message && err.message.includes('timeout'));
        if (isTimeout && retryCount < 2) {
          console.warn(
            `[Player] _replaceCurrentTrackAudio(${
              track?.id
            }) timeout, retrying (${retryCount + 1}/2)...`
          );
          return delay(1000).then(() =>
            this._replaceCurrentTrackAudio(
              track,
              autoplay,
              isCacheNextTrack,
              ifUnplayableThen,
              retryCount + 1
            )
          );
        }
        console.error(
          `[Player] _replaceCurrentTrackAudio(${track?.id}) failed:`,
          err
        );
        if (track?.id === this.currentTrackID) {
          store.dispatch('showToast', `加载音频失败，请重试`);
          Howler.unload();
          this._howler = null;
          this._setPlaying(false);
        }
        return false;
      });
  }
  _getUpcomingTrackIDs(maxCount = 2) {
    const ids = [];
    const seen = new Set([this.currentTrackID]);
    const pushId = id => {
      if (id !== undefined && id !== null && !seen.has(id)) {
        seen.add(id);
        ids.push(id);
      }
    };

    for (const id of this._playNextList || []) {
      pushId(id);
      if (ids.length >= maxCount) return ids;
    }

    const list = this.list || [];
    if (list.length === 0) return ids;
    let cursor = this.current;
    for (let step = 0; step < maxCount && ids.length < maxCount; step++) {
      let nextIdx = this._reversed ? cursor - 1 : cursor + 1;
      if (nextIdx < 0 || nextIdx >= list.length) {
        if (this.repeatMode === 'on') {
          nextIdx = this._reversed ? list.length - 1 : 0;
        } else {
          break;
        }
      }
      pushId(list[nextIdx]);
      cursor = nextIdx;
    }
    return ids;
  }
  _cacheNextTrack(delayMs = 0) {
    const nonce = this._replaceTrackNonce;
    const runNonce = ++_preloadRunNonce;
    if (_preloadTimer) {
      clearTimeout(_preloadTimer);
      _preloadTimer = null;
    }
    const runPreload = async () => {
      _preloadTimer = null;
      if (nonce !== this._replaceTrackNonce || runNonce !== _preloadRunNonce) {
        return;
      }
      const upcomingIds = this._getUpcomingTrackIDs(2);
      for (const nextTrackID of upcomingIds) {
        if (nonce !== this._replaceTrackNonce || runNonce !== _preloadRunNonce) {
          return;
        }
        try {
          const data = await getTrackDetail(nextTrackID);
          if (
            nonce !== this._replaceTrackNonce ||
            runNonce !== _preloadRunNonce
          ) {
            return;
          }
          const track = data?.songs?.[0];
          if (track) {
            await this._getAudioSource(track, true);
          }
        } catch {
          // Low-priority preload failure is silently ignored
        }
      }
    };
    if (delayMs > 0) {
      _preloadTimer = setTimeout(runPreload, delayMs);
    } else {
      runPreload();
    }
  }
  _loadSelfFromLocalStorage() {
    const player = JSON.parse(localStorage.getItem('player'));
    if (!player) return;
    for (const [key, value] of Object.entries(player)) {
      this[key] = value;
    }
  }
  _initMediaSession() {
    if (typeof navigator === 'undefined' || !('mediaSession' in navigator)) {
      return;
    }
    const bindAction = (action, handler) => {
      try {
        navigator.mediaSession.setActionHandler(action, handler);
      } catch {
        // Unsupported action on this browser/WebKit version
      }
    };
    bindAction('play', () => {
      this._self().play();
    });
    bindAction('pause', () => {
      this._self().pause();
    });
    bindAction('previoustrack', () => {
      this._self().playPrevTrack();
    });
    bindAction('nexttrack', () => {
      this._self().playNextTrack();
    });
    bindAction('stop', () => {
      this._self().pause();
    });
    bindAction('seekto', event => {
      if (typeof event?.seekTime === 'number' && Number.isFinite(event.seekTime)) {
        this._self().seek(event.seekTime);
        this._updateMediaSessionPositionState();
      }
    });
    bindAction('seekbackward', event => {
      this._self().seek(Math.max(0, this.seek() - (event?.seekOffset || 10)));
      this._updateMediaSessionPositionState();
    });
    bindAction('seekforward', event => {
      this._self().seek(this.seek() + (event?.seekOffset || 10));
      this._updateMediaSessionPositionState();
    });
  }
  _updateMediaSessionMetaData(track) {
    // Ahead of the mediaSession guard on purpose: the mini player needs the
    // new track label even where mediaSession is unavailable.
    this._sendMiniState();
    this._sendMiniLyrics(track);
    if (typeof navigator === 'undefined' || 'mediaSession' in navigator === false) {
      return;
    }
    this._initMediaSession();
    const artists = (track.ar || track.artists || [])
      .map(a => a?.name)
      .filter(Boolean);
    const albumObj = track.al || track.album || {};
    const resolveArtworkUrl = size => {
      const raw = resizeImage(albumObj.picUrl, size);
      if (!isTauriEnv() && typeof window !== 'undefined' && raw) {
        try {
          return new URL(raw, window.location.origin).href;
        } catch {
          return raw;
        }
      }
      return raw;
    };
    const artwork = [224, 512]
      .map(size => ({
        src: resolveArtworkUrl(size),
        sizes: `${size}x${size}`,
      }))
      .filter(item => Boolean(item.src));
    const metadata = {
      title: track.name || 'Oto',
      artist: artists.join(', '),
      album: albumObj.name || '',
      artwork,
      length: this.currentTrackDuration,
      trackId: this.current,
      url: '/trackid/' + track.id,
    };

    try {
      navigator.mediaSession.metadata = new window.MediaMetadata(metadata);
    } catch (err) {
      console.warn('[Player] MediaMetadata update failed:', err);
    }
    this._updateMediaSessionPositionState();
    if (isCreateMpris) {
      this._updateMprisState(track, metadata);
    }
  }
  // OSDLyrics 会检测 Mpris 状态并寻找对应歌词文件，所以要在更新 Mpris 状态之前保证歌词下载完成
  async _updateMprisState(track, metadata) {
    if (!store.state.settings.enableOsdlyricsSupport) {
      return electronAPI?.send('metadata', metadata);
    }

    let lyricContent = await getLyric(track.id);

    if (!lyricContent.lrc || !lyricContent.lrc.lyric) {
      return electronAPI?.send('metadata', metadata);
    }

    electronAPI.send('sendLyrics', {
      track,
      lyrics: lyricContent.lrc.lyric,
    });

    electronAPI.on('saveLyricFinished', () => {
      electronAPI?.send('metadata', metadata);
    });
  }
  _updateMediaSessionPositionState() {
    if (typeof navigator === 'undefined' || 'mediaSession' in navigator === false) {
      return;
    }
    if ('setPositionState' in navigator.mediaSession) {
      const howlerDuration =
        typeof this._howler?.duration === 'function'
          ? this._howler.duration()
          : 0;
      const trackDuration =
        Number.isFinite(howlerDuration) && howlerDuration > 0
          ? howlerDuration
          : Number(this.currentTrack?.dt || 0) / 1000;
      if (!Number.isFinite(trackDuration) || trackDuration <= 0) return;
      const rawPos = Number(this.seek());
      const position = Number.isFinite(rawPos)
        ? Math.max(0, Math.min(rawPos, trackDuration))
        : 0;
      try {
        navigator.mediaSession.setPositionState({
          duration: trackDuration,
          playbackRate: 1.0,
          position,
        });
      } catch {
        // Ignore transient invalid state on WebKit
      }
    }
  }
  _nextTrackCallback() {
    this._scrobble(this._currentTrack, 0, true);
    if (this.repeatMode === 'one') {
      this._lastReplaceId = null;
      this._replaceCurrentTrack(this.currentTrackID);
    } else {
      this.playNextTrack();
    }
  }
  _playDiscordPresence(track, seekTime = 0) {
    if (
      process.env.IS_ELECTRON !== true ||
      store.state.settings.enableDiscordRichPresence === false
    ) {
      return null;
    }
    let copyTrack = { ...track };
    copyTrack.dt -= seekTime * 1000;
    electronAPI?.send('playDiscordPresence', copyTrack);
  }
  _pauseDiscordPresence(track) {
    if (
      process.env.IS_ELECTRON !== true ||
      store.state.settings.enableDiscordRichPresence === false
    ) {
      return null;
    }
    electronAPI?.send('pauseDiscordPresence', track);
  }
  appendTrack(trackID) {
    this.list.append(trackID);
  }
  playNextTrack() {
    // TODO: 切换歌曲时增加加载中的状态
    const [trackID, index] = this._getNextTrack();
    if (trackID === undefined) {
      this._howler?.stop();
      this._setPlaying(false);
      return false;
    }
    let next = index;
    if (index === INDEX_IN_PLAY_NEXT) {
      this._playNextList.shift();
      this.scheduleSaveToLocalStorage();
      next = this.current;
    }
    this.current = next;
    this._replaceCurrentTrack(trackID);
    return true;
  }
  playPrevTrack() {
    const [trackID, index] = this._getPrevTrack();
    if (trackID === undefined) return false;
    this.current = index;
    this._replaceCurrentTrack(
      trackID,
      true,
      UNPLAYABLE_CONDITION.PLAY_PREV_TRACK
    );
    return true;
  }
  scheduleSaveToLocalStorage(delayMs = SAVE_DEBOUNCE_MS) {
    const ps = this._persistence;
    ps.saveDirty = true;
    if (ps.saveTimer !== null) {
      clearTimeout(ps.saveTimer);
    }
    ps.saveTimer = setTimeout(() => {
      ps.saveTimer = null;
      if (ps.saveDirty) {
        this.saveSelfToLocalStorage();
      }
    }, delayMs);
  }
  _saveProgressToLocalStorage(progress = this._progress, force = false) {
    if (typeof progress !== 'number' || !Number.isFinite(progress)) return;
    const ps = this._persistence;
    if (!force && ps.lastProgressSaved === progress) return;
    const now = Date.now();
    const elapsed = now - ps.lastProgressSavedAt;
    if (
      !force &&
      ps.lastProgressSavedAt > 0 &&
      elapsed >= 0 &&
      elapsed < PROGRESS_CHECKPOINT_MS
    ) {
      return;
    }
    ps.lastProgressSaved = progress;
    ps.lastProgressSavedAt = now;
    localStorage.setItem('playerCurrentTrackTime', String(progress));
  }
  flushLocalStorage(forceProgress = true) {
    const ps = this._persistence;
    if (ps.saveDirty) {
      this.saveSelfToLocalStorage();
    }
    if (
      forceProgress &&
      typeof this._progress === 'number' &&
      Number.isFinite(this._progress) &&
      ps.lastProgressSaved !== this._progress
    ) {
      this._saveProgressToLocalStorage(this._progress, true);
    }
  }
  saveSelfToLocalStorage() {
    const ps = this._persistence;
    if (ps.saveTimer !== null) {
      clearTimeout(ps.saveTimer);
      ps.saveTimer = null;
    }
    ps.saveDirty = false;
    let player = {};
    for (let [key, value] of Object.entries(this)) {
      if (NON_PERSISTED_PLAYER_KEYS.has(key)) continue;
      player[key] = value;
    }

    localStorage.setItem('player', JSON.stringify(player));
  }

  pause() {
    if (!this._howler) return;
    this._setPlaying(false);
    this.flushLocalStorage(true);
    if (!isTauriEnv()) {
      // On Web / iOS PWA: pause synchronously without zeroing audio.volume,
      // so Control Center / AirPods direct resume stays at full volume.
      this._howler.pause();
      setTitle(null);
      this._updateMediaSessionPositionState();
      return;
    }
    this._howler.once('fade', () => {
      this._howler?.pause();
      this._setPlaying(false);
      setTitle(null);
      this._pauseDiscordPresence(this._currentTrack);
    });
    this._howler.fade(this.volume, 0, PLAY_PAUSE_FADE_DURATION);
  }
  play() {
    if (this._howler?.playing()) return;

    // 音源加载失败后 _howler 会被清空（见 _replaceCurrentTrackAudio），
    // 此时把播放键当作重试入口，而不是静默无响应
    if (this._howler === null) {
      if (this._enabled && this.currentTrackID) {
        this._replaceCurrentTrack(this.currentTrackID);
      }
      return;
    }

    this._howler.volume(this.volume);
    this._self()._enabled = true;

    if (!isTauriEnv()) {
      this._setPlaying(true);
      this._howler.play();
      return;
    }

    this._setPlaying(true);

    this._howler.once('play', () => {
      this._howler?.fade(0, this.volume, PLAY_PAUSE_FADE_DURATION);

      // 播放时确保开启player.
      // 避免因"忘记设置"导致在播放时播放器不显示的Bug
      this._self()._enabled = true;
      this._setPlaying(true);
      if (this._currentTrack.name) {
        setTitle(this._currentTrack);
      }
      this._playDiscordPresence(this._currentTrack, this.seek());
    });

    this._howler.play();
  }
  playOrPause() {
    if (this._howler?.playing()) {
      this.pause();
    } else {
      this.play();
    }
  }
  seek(time = null, sendMpris = true) {
    if (isCreateMpris && sendMpris && time) {
      electronAPI?.send('seeked', time);
    }
    if (time !== null) {
      this._howler?.seek(time);
      if (this._playing)
        this._playDiscordPresence(this._currentTrack, this.seek(null, false));
    }
    return this._howler === null ? 0 : this._howler.seek();
  }
  mute() {
    if (this.volume === 0) {
      this.volume = this._volumeBeforeMuted;
    } else {
      this._volumeBeforeMuted = this.volume;
      this.volume = 0;
    }
  }
  setOutputDevice() {
    if (this._howler?._sounds.length <= 0 || !this._howler?._sounds[0]._node) {
      return;
    }
    this._howler?._sounds[0]._node.setSinkId(store.state.settings.outputDevice);
  }

  replacePlaylist(
    trackIDs,
    playlistSourceID,
    playlistSourceType,
    autoPlayTrackID = 'first'
  ) {
    if (this._currentTrack?.name) {
      this._scrobble(this.currentTrack, this._howler?.seek());
      this._skipNextScrobble = true;
    }
    this.list = trackIDs;
    this.current = 0;
    this._self()._playlistSource = {
      type: playlistSourceType,
      id: playlistSourceID,
    };
    if (
      (playlistSourceType === 'playlist' || playlistSourceType === 'liked') &&
      Number(playlistSourceID) > 0
    ) {
      scrobble({
        id: 0,
        sourceid: Number(playlistSourceID),
        time: 0,
      })
        .then(() => {
          store.dispatch('fetchLikedPlaylist');
        })
        .catch(() => {});
    }
    if (this.shuffle) this._shuffleTheList(autoPlayTrackID);
    if (autoPlayTrackID === 'first') {
      this._replaceCurrentTrack(this.list[0]);
    } else {
      const idx = this.list.findIndex(
        tid => String(tid) === String(autoPlayTrackID)
      );
      this.current = idx >= 0 ? idx : 0;
      this._replaceCurrentTrack(autoPlayTrackID);
    }
  }
  playAlbumByID(id, trackID = 'first') {
    getAlbum(String(id)).then(data => {
      let trackIDs = (data.songs || []).map(t => t.id);
      this.replacePlaylist(trackIDs, String(id), 'album', trackID);
    });
  }
  playPlaylistByID(id, trackID = 'first', noCache = false) {
    console.debug(
      `[debug][Player.js] playPlaylistByID 👉 id:${id} trackID:${trackID} noCache:${noCache}`
    );
    getPlaylistDetail(id, noCache).then(data => {
      let trackIDs = data.playlist.trackIds.map(t => t.id);
      this.replacePlaylist(trackIDs, id, 'playlist', trackID);
    });
  }
  playArtistByID(id, trackID = 'first') {
    getArtist(String(id)).then(data => {
      let songs =
        data.hotSongs && data.hotSongs.length > 0
          ? data.hotSongs
          : data.localSongs || [];
      let trackIDs = songs.map(t => t.id);
      this.replacePlaylist(trackIDs, String(id), 'artist', trackID);
    });
  }
  playTrackOnListByID(id, listName = 'default') {
    if (listName === 'default') {
      const idx = this.list.findIndex(t => String(t) === String(id));
      if (idx >= 0) {
        this.current = idx;
      }
    }
    this._replaceCurrentTrack(id);
  }
  addTrackToPlayNext(trackID, playNow = false) {
    this._self()._playNextList.push(trackID);
    this.scheduleSaveToLocalStorage();
    if (playNow) {
      this.playNextTrack();
    }
  }
  _scheduleVolumeMiniSync(delayMs = VOLUME_MINI_THROTTLE_MS) {
    const ps = this._persistence;
    if (ps.volumeMiniTimer !== null) {
      clearTimeout(ps.volumeMiniTimer);
    }
    ps.volumeMiniTimer = setTimeout(() => {
      ps.volumeMiniTimer = null;
      this._sendMiniState();
    }, delayMs);
  }
  scheduleSendSelfToIpcMain() {
    if (process.env.IS_ELECTRON !== true) return;
    const ps = this._persistence;
    if (ps.ipcScheduled) return;
    ps.ipcScheduled = true;
    queueMicrotask(() => {
      ps.ipcScheduled = false;
      this.sendSelfToIpcMain();
    });
  }
  sendSelfToIpcMain() {
    if (process.env.IS_ELECTRON !== true) return false;
    let liked = store.state.liked.songs.includes(this.currentTrack.id);
    electronAPI?.send('player', {
      playing: this.playing,
      likedCurrentTrack: liked,
    });
    setTrayLikeState(liked);
    this._sendMiniState();
  }

  switchRepeatMode() {
    if (this._repeatMode === 'on') {
      this.repeatMode = 'one';
    } else if (this._repeatMode === 'one') {
      this.repeatMode = 'off';
    } else {
      this.repeatMode = 'on';
    }
    if (isCreateMpris) {
      electronAPI?.send('switchRepeatMode', this.repeatMode);
    }
    this._sendMiniState();
  }
  switchShuffle() {
    this.shuffle = !this.shuffle;
    if (isCreateMpris) {
      electronAPI?.send('switchShuffle', this.shuffle);
    }
    this._sendMiniState();
  }
  switchReversed() {
    this.reversed = !this.reversed;
  }

  clearPlayNextList() {
    this._self()._playNextList = [];
  }
  removeTrackFromQueue(index) {
    this._self()._playNextList.splice(index, 1);
    this.scheduleSaveToLocalStorage();
  }
}
