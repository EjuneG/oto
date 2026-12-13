#!/usr/bin/env node
/**
 * P3 Track D — Frontend Benchmark & Regression Suite
 *
 * Measures real production components/modules via Vite 8 ModuleRunner + JSDOM:
 *   1. 2,000-track TrackList.vue mount, DOM node count, scroll & interaction correctness
 *   2. 60s playback tick loop + track switch + volume drag + 30s paused + Vuex mutations:
 *      exact localStorage.setItem counts, JSON.stringify bytes/ms, IPC counts
 *   3. /user/record call count on single & 5x concurrent fetchPlayHistory
 *   4. Cover thumbnail URL (?w=<px>) handling via filters.js
 *   5. Vite production build CSS bundle size (raw & gzip)
 */

import { performance } from 'node:perf_hooks';
import { readdirSync, readFileSync } from 'node:fs';
import { gzipSync } from 'node:zlib';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { JSDOM } from 'jsdom';
import { createServer, build as viteBuild } from 'vite';

const __dirname = path.dirname(fileURLToPath(import.meta.url));
const ROOT = path.resolve(__dirname, '..');

function setupDomGlobals() {
  const dom = new JSDOM(
    '<!doctype html><html><body><div id="app"><main class="app-main"><div id="mount"></div></main></div></body></html>',
    { url: 'http://localhost:20201/' }
  );

  const { window } = dom;
  globalThis.window = window;
  globalThis.document = window.document;
  globalThis.location = window.location;
  globalThis.history = window.history;
  Object.defineProperty(globalThis, 'navigator', {
    value: window.navigator,
    configurable: true,
  });
  globalThis.HTMLElement = window.HTMLElement;
  globalThis.Element = window.Element;
  globalThis.Node = window.Node;
  globalThis.Event = window.Event;
  globalThis.CustomEvent = window.CustomEvent;
  globalThis.MouseEvent = window.MouseEvent;
  globalThis.KeyboardEvent = window.KeyboardEvent;
  globalThis.MutationObserver = window.MutationObserver;
  globalThis.SVGElement = window.SVGElement;
  globalThis.getComputedStyle = window.getComputedStyle.bind(window);
  globalThis.matchMedia =
    window.matchMedia ||
    (() => ({
      matches: false,
      addListener() {},
      removeListener() {},
      addEventListener() {},
      removeEventListener() {},
    }));

  globalThis.indexedDB = {
    deleteDatabase() {},
  };
  globalThis.MediaMetadata = class MediaMetadata {
    constructor(init) {
      Object.assign(this, init);
    }
  };
  window.MediaMetadata = globalThis.MediaMetadata;

  // Capture Player's 1000ms interval deterministically regardless of module load order
  const capturedIntervals = [];
  const origSetInterval = globalThis.setInterval;
  const origClearInterval = globalThis.clearInterval;
  const wrappedSetInterval = (fn, ms, ...args) => {
    if (ms === 1000) {
      const entry = { id: 900000 + capturedIntervals.length + 1, fn, ms, cleared: false };
      capturedIntervals.push(entry);
      return entry.id;
    }
    return origSetInterval(fn, ms, ...args);
  };
  const wrappedClearInterval = id => {
    const found = capturedIntervals.find(e => e.id === id);
    if (found) {
      found.cleared = true;
      return;
    }
    return origClearInterval(id);
  };
  globalThis.setInterval = wrappedSetInterval;
  globalThis.clearInterval = wrappedClearInterval;
  window.setInterval = wrappedSetInterval;
  window.clearInterval = wrappedClearInterval;
  // Controlled ResizeObserver stub for JSDOM
  globalThis.ResizeObserver =
    window.ResizeObserver ||
    class ResizeObserver {
      constructor(cb) {
        this._cb = cb;
      }
      observe() {}
      unobserve() {}
      disconnect() {}
    };

  // Controlled rAF queue so we can deterministically step frames
  let nextRafId = 1;
  const rafCallbacks = new Map();
  window.requestAnimationFrame = cb => {
    const id = nextRafId++;
    rafCallbacks.set(id, cb);
    return id;
  };
  window.cancelAnimationFrame = id => {
    rafCallbacks.delete(id);
  };
  globalThis.requestAnimationFrame = window.requestAnimationFrame;
  globalThis.cancelAnimationFrame = window.cancelAnimationFrame;

  const flushRaf = (maxFrames = 60) => {
    let frames = 0;
    while (rafCallbacks.size > 0 && frames < maxFrames) {
      const batch = Array.from(rafCallbacks.entries());
      rafCallbacks.clear();
      const ts = performance.now();
      for (const [, cb] of batch) {
        cb(ts);
      }
      frames++;
    }
    return frames;
  };

  // Instrumentable localStorage
  const lsStore = new Map();
  const lsStats = {
    totalSetItem: 0,
    byKey: {},
    totalBytes: 0,
    setItemMs: 0,
  };
  const resetLsStats = () => {
    lsStats.totalSetItem = 0;
    lsStats.byKey = {};
    lsStats.totalBytes = 0;
    lsStats.setItemMs = 0;
  };

  const instrumentedStorage = {
    getItem(k) {
      return lsStore.has(String(k)) ? lsStore.get(String(k)) : null;
    },
    setItem(k, v) {
      const t0 = performance.now();
      const key = String(k);
      const val = String(v);
      lsStore.set(key, val);
      lsStats.totalSetItem++;
      lsStats.byKey[key] = (lsStats.byKey[key] || 0) + 1;
      lsStats.totalBytes += Buffer.byteLength(val, 'utf8');
      lsStats.setItemMs += performance.now() - t0;
    },
    removeItem(k) {
      lsStore.delete(String(k));
    },
    clear() {
      lsStore.clear();
    },
    get length() {
      return lsStore.size;
    },
    key(i) {
      return Array.from(lsStore.keys())[i] ?? null;
    },
  };

  Object.defineProperty(window, 'localStorage', {
    value: instrumentedStorage,
    configurable: true,
  });
  globalThis.localStorage = instrumentedStorage;

  // Mock Tauri IPC + electronAPI
  const ipcStats = {
    miniPlayerState: 0,
    miniPlayerStateWhilePaused: 0,
    lastMiniPayload: null,
    mprisProgress: 0,
    playerEvents: 0,
    userRecordCalls: 0,
  };
  let mockIsPlaying = false;
  let userRecordDelayMs = 15;

  const mockHistoryRows = Array.from({ length: 20 }, (_, i) => ({
    playCount: 50 - i,
    song: {
      id: 9000 + i,
      name: `History Track ${i + 1}`,
      dt: 210000,
      ar: [{ id: 100 + i, name: `Artist ${i + 1}` }],
      al: {
        id: 200 + i,
        name: `Album ${i + 1}`,
        picUrl: `otocover://localhost/hist_${i}.jpg`,
      },
    },
  }));

  window.__TAURI__ = {
    core: {
      invoke: async (cmd, args = {}) => {
        if (cmd === 'ipc_send') {
          const { channel, payload } = args;
          if (channel === 'mini:player-state') {
            ipcStats.miniPlayerState++;
            ipcStats.lastMiniPayload = payload;
            if (payload && payload.playing === false && !mockIsPlaying) {
              ipcStats.miniPlayerStateWhilePaused++;
            }
          } else if (channel === 'playerCurrentTrackTime') {
            ipcStats.mprisProgress++;
          } else if (channel === 'player') {
            ipcStats.playerEvents++;
          }
          return { ok: true };
        }
        if (cmd === 'api_request') {
          if (args.url === '/user/record') {
            ipcStats.userRecordCalls++;
            await new Promise(r => setTimeout(r, userRecordDelayMs));
            return {
              code: 200,
              allData: mockHistoryRows.map(r => ({
                playCount: r.playCount,
                song: { ...r.song },
              })),
              weekData: mockHistoryRows.map(r => ({
                playCount: r.playCount,
                song: { ...r.song },
              })),
            };
          }
          if (args.url === '/song/detail') {
            return { code: 200, songs: [], privileges: [] };
          }
          return { code: 200 };
        }
        return { ok: true };
      },
    },
    event: {
      listen: async () => () => {},
      emit: async () => {},
    },
  };

  window.electronAPI = {
    send(channel, payload) {
      if (channel === 'mini:player-state') {
        ipcStats.miniPlayerState++;
        if (payload && payload.playing === false && !mockIsPlaying) {
          ipcStats.miniPlayerStateWhilePaused++;
        }
      } else if (channel === 'playerCurrentTrackTime') {
        ipcStats.mprisProgress++;
      } else if (channel === 'player') {
        ipcStats.playerEvents++;
      }
    },
    on() {},
    invoke: async () => ({}),
  };

  // Match vite.config.js define
  globalThis.process = globalThis.process || {};
  process.env = {
    ...process.env,
    IS_ELECTRON: true,
    IS_TAURI: true,
    VUE_APP_NETEASE_API_URL: '/api',
    VUE_APP_ELECTRON_API_URL: '/api',
  };

  return {
    dom,
    window,
    flushRaf,
    lsStats,
    resetLsStats,
    ipcStats,
    capturedIntervals,
    restoreIntervals: () => {
      globalThis.setInterval = origSetInterval;
      globalThis.clearInterval = origClearInterval;
    },
    setMockPlaying: v => {
      mockIsPlaying = v;
    },
  };
}

function makeTracks(count) {
  return Array.from({ length: count }, (_, i) => ({
    id: 100000 + i,
    name: `Track Number ${i + 1} — Studio Tape`,
    dt: 185000 + (i % 120) * 1000,
    playable: true,
    privilege: { pl: 320000 },
    ar: [{ id: 10 + (i % 50), name: `Artist ${(i % 50) + 1}` }],
    al: {
      id: 500 + (i % 100),
      name: `Album ${(i % 100) + 1}`,
      picUrl: `otocover://localhost/cover_${i % 100}.jpg`,
    },
    alia: [],
    tns: [],
  }));
}

async function benchTrackList(runner, env, { createApp, h, nextTick, ref, createStore }) {
  const TrackList = (await runner.import('/src/components/TrackList.vue')).default;

  const mainEl = env.window.document.querySelector('main.app-main');
  const mountEl = env.window.document.getElementById('mount');
  mountEl.innerHTML = '';

  // Simulate realistic 800px tall scroll container with 240px playlist header above TrackList
  const HEADER_HEIGHT = 240;
  const VIEWPORT_HEIGHT = 800;
  let simulatedScrollTop = 0;

  Object.defineProperty(mainEl, 'clientHeight', {
    get: () => VIEWPORT_HEIGHT,
    configurable: true,
  });
  Object.defineProperty(mainEl, 'scrollTop', {
    get: () => simulatedScrollTop,
    set: v => {
      simulatedScrollTop = Number(v) || 0;
    },
    configurable: true,
  });
  mainEl.getBoundingClientRect = () => ({
    top: 0,
    bottom: VIEWPORT_HEIGHT,
    left: 0,
    right: 1140,
    width: 1140,
    height: VIEWPORT_HEIGHT,
  });

  const tracks2000 = makeTracks(2000);
  const tracksRef = ref(tracks2000);

  const mockStore = createStore({
    state: () => ({
      liked: { songs: [100000, 100005, 101000], cloudDisk: [] },
      player: {
        currentTrack: tracks2000[1000],
        playPlaylistByID() {},
        playAlbumByID() {},
        replacePlaylist() {},
        addTrackToPlayNext() {},
        playTrackOnListByID() {},
        removeTrackFromQueue() {},
      },
      settings: { subTitleDefault: false },
    }),
    getters: {
      likedSongIdSet: state => new Set(state.liked.songs),
    },
    mutations: {
      updateModal() {},
      updateLikedXXX() {},
    },
    actions: {
      nextTrack() {},
      showToast() {},
      likeATrack() {},
      fetchLikedPlaylist() {},
    },
  });

  let trackListVm = null;
  const app = createApp({
    provide() {
      return {
        getMainRef: () => mainEl,
      };
    },
    render() {
      return h(TrackList, {
        ref: el => {
          trackListVm = el;
        },
        tracks: tracksRef.value,
        type: 'playlist',
        id: 42,
      });
    },
  });
  app.use(mockStore);
  app.config.globalProperties.$t = key => key;
  app.config.globalProperties.$route = { name: 'playlist', params: { id: '42' } };
  app.config.globalProperties.$router = { push() {} };
  app.component('SvgIcon', { props: ['iconClass'], render: () => h('svg') });
  app.component('RouterLink', {
    props: ['to'],
    render() {
      return h('a', {}, this.$slots.default?.());
    },
  });

  // Patch root element getBoundingClientRect right after mount so scroll geometry is realistic
  const t0 = performance.now();
  app.mount(mountEl);
  await nextTick();
  const rootEl = mountEl.querySelector('.track-list');
  if (rootEl) {
    rootEl.getBoundingClientRect = () => ({
      top: HEADER_HEIGHT - simulatedScrollTop,
      bottom: HEADER_HEIGHT - simulatedScrollTop + 2000 * 64,
      left: 0,
      right: 1140,
      width: 1140,
      height: 2000 * 64,
    });
  }
  const initialMountMs = performance.now() - t0;

  // Step through frames so progressive-mount finishes (or virtual list settles)
  const tRaf0 = performance.now();
  const rafFramesRun = env.flushRaf(80);
  await nextTick();
  const settledMs = performance.now() - t0;
  const rafWorkMs = performance.now() - tRaf0;

  const mountedTracksTop = mountEl.querySelectorAll('.track').length;
  const totalDomNodesTop = mountEl.querySelectorAll('*').length;
  const firstImgSrc = mountEl.querySelector('.track img')?.getAttribute('src') || '';

  // Scroll to track #1000 (scrollTop = HEADER_HEIGHT + 1000 * 64)
  const tScroll0 = performance.now();
  simulatedScrollTop = HEADER_HEIGHT + 1000 * 64;
  mainEl.dispatchEvent(new env.window.Event('scroll'));
  env.flushRaf(10);
  await nextTick();
  const scrollMidMs = performance.now() - tScroll0;

  const mountedTracksMid = mountEl.querySelectorAll('.track').length;
  const totalDomNodesMid = mountEl.querySelectorAll('*').length;

  // Verify playing track #1000 is rendered & highlighted at scrollTop = mid
  const playingEls = mountEl.querySelectorAll('.track.playing');
  const playingHighlighted = playingEls.length === 1;
  const playingTitle = playingEls[0]?.querySelector('.title')?.textContent?.trim() || '';

  // Verify selection (click + Ctrl+click toggle + Shift+click range + Ctrl+A + Escape)
  // AND context menu right-click at scrolled index 1002
  let selectionOk = false;
  let contextMenuOk = false;
  if (trackListVm) {
    // Click index 1000
    trackListVm.handleClick({ shiftKey: false, ctrlKey: false, metaKey: false, target: null }, 1000);
    // Ctrl+click index 1002 -> adds 1002
    trackListVm.handleClick({ shiftKey: false, ctrlKey: true, metaKey: false, target: null }, 1002);
    const ctrlAdded = trackListVm.selectedIndexes.length === 2;
    // Ctrl+click index 1002 again -> removes 1002
    trackListVm.handleClick({ shiftKey: false, ctrlKey: true, metaKey: false, target: null }, 1002);
    const ctrlRemoved = trackListVm.selectedIndexes.length === 1;
    // Reset anchor to 1000 then Shift+click index 1004 -> selects 1000..1004 (5 tracks)
    trackListVm.handleClick({ shiftKey: false, ctrlKey: false, metaKey: false, target: null }, 1000);
    trackListVm.handleClick(
      { shiftKey: true, ctrlKey: false, metaKey: false, preventDefault() {}, target: null },
      1004
    );
    await nextTick();
    const shiftCount = trackListVm.selectedIndexes.length;
    const domSelectedCount = mountEl.querySelectorAll('.track.selected').length;
    // Ctrl+A -> selects all 2000 tracks
    trackListVm.handleKeydown({
      target: { tagName: 'DIV' },
      ctrlKey: true,
      metaKey: false,
      key: 'a',
      preventDefault() {},
    });
    const selectAllCount = trackListVm.selectedIndexes.length;
    // Escape -> clears selection
    trackListVm.handleKeydown({
      target: { tagName: 'DIV' },
      ctrlKey: false,
      metaKey: false,
      key: 'Escape',
      preventDefault() {},
    });
    const clearedCount = trackListVm.selectedIndexes.length;
    selectionOk =
      ctrlAdded &&
      ctrlRemoved &&
      shiftCount === 5 &&
      domSelectedCount === 5 &&
      selectAllCount === 2000 &&
      clearedCount === 0;

    // Context menu at scrolled track #1002
    if (trackListVm.$refs?.menu) {
      trackListVm.$refs.menu.openMenu = () => {};
    }
    trackListVm.openMenu({}, tracks2000[1002], 1002);
    contextMenuOk =
      trackListVm.rightClickedTrack?.id === tracks2000[1002].id &&
      trackListVm.rightClickedTrackIndex === 1002;
    trackListVm.closeMenu();
  }

  // Verify album mode & tracklist mode render cleanly with bounded DOM
  const mountModeCheck = async (modeType, count) => {
    const modeEl = env.window.document.createElement('div');
    mountEl.appendChild(modeEl);
    const modeTracks =
      modeType === 'cloudDisk'
        ? makeTracks(count).map(t => ({
            songId: t.id,
            songName: t.name,
            simpleSong: t,
          }))
        : makeTracks(count);
    const modeApp = createApp({
      provide() {
        return { getMainRef: () => mainEl };
      },
      render() {
        return h(TrackList, {
          tracks: modeTracks,
          type: modeType,
          id: 99,
        });
      },
    });
    modeApp.use(mockStore);
    modeApp.config.globalProperties.$t = key => key;
    modeApp.config.globalProperties.$route = { name: modeType, params: { id: '99' } };
    modeApp.config.globalProperties.$router = { push() {} };
    modeApp.component('SvgIcon', { props: ['iconClass'], render: () => h('svg') });
    modeApp.component('RouterLink', {
      props: ['to'],
      render() {
        return h('a', {}, this.$slots.default?.());
      },
    });
    modeApp.mount(modeEl);
    await nextTick();
    env.flushRaf(10);
    await nextTick();
    const mounted = modeEl.querySelectorAll('.track').length;
    modeApp.unmount();
    modeEl.remove();
    return mounted;
  };
  simulatedScrollTop = 0;
  const albumModeMounted200 = await mountModeCheck('album', 200);
  const tracklistModeMounted200 = await mountModeCheck('tracklist', 200);
  const cloudDiskModeMounted200 = await mountModeCheck('cloudDisk', 200);

  // Verify list-shrink edge case while still scrolled past new height (2000 -> 100 at scrollTop = 64240)
  tracksRef.value = makeTracks(100);
  env.flushRaf(10);
  await nextTick();
  const shrunkWhileScrolledMounted = mountEl.querySelectorAll('.track').length;

  // Verify small list (<50 items) still mounts all items cleanly
  tracksRef.value = makeTracks(12);
  simulatedScrollTop = 0;
  mainEl.dispatchEvent(new env.window.Event('scroll'));
  env.flushRaf(10);
  await nextTick();
  const smallListCount = mountEl.querySelectorAll('.track').length;

  app.unmount();

  return {
    initialMountMs: Number(initialMountMs.toFixed(2)),
    rafWorkMs: Number(rafWorkMs.toFixed(2)),
    settledTotalMs: Number(settledMs.toFixed(2)),
    rafFramesRun,
    mountedTracksTop,
    totalDomNodesTop,
    mountedTracksMid,
    totalDomNodesMid,
    scrollMidMs: Number(scrollMidMs.toFixed(2)),
    playingHighlighted,
    playingTitle,
    selectionOk,
    contextMenuOk,
    shrunkWhileScrolledMounted,
    albumModeMounted200,
    tracklistModeMounted200,
    cloudDiskModeMounted200,
    smallListCount,
    firstImgSrc,
  };
}

async function benchPlaybackPersistence(runner, env) {
  const origSetTimeout = globalThis.setTimeout;
  const origClearTimeout = globalThis.clearTimeout;
  const origDateNow = Date.now;

  let virtualNow = origDateNow();
  Date.now = () => virtualNow;

  // Virtual timeout queue so debounced saves fire deterministically when we advance virtual time
  let nextTimeoutId = 1;
  const timeouts = new Map();
  const virtualSetTimeout = (fn, ms = 0) => {
    const id = nextTimeoutId++;
    timeouts.set(id, { fn, due: virtualNow + Number(ms || 0) });
    return id;
  };
  const virtualClearTimeout = id => {
    timeouts.delete(id);
  };
  globalThis.setTimeout = virtualSetTimeout;
  globalThis.clearTimeout = virtualClearTimeout;
  env.window.setTimeout = virtualSetTimeout;
  env.window.clearTimeout = virtualClearTimeout;

  const advanceTime = ms => {
    const target = virtualNow + ms;
    while (true) {
      let earliestId = null;
      let earliestDue = Infinity;
      for (const [id, t] of timeouts.entries()) {
        if (t.due <= target && t.due < earliestDue) {
          earliestDue = t.due;
          earliestId = id;
        }
      }
      if (earliestId === null) break;
      const entry = timeouts.get(earliestId);
      timeouts.delete(earliestId);
      virtualNow = entry.due;
      entry.fn();
    }
    virtualNow = target;
  };

  // Measure JSON.stringify cost too
  const origStringify = JSON.stringify;
  let stringifyCalls = 0;
  let stringifyBytes = 0;
  let stringifyMs = 0;
  const resetStringify = () => {
    stringifyCalls = 0;
    stringifyBytes = 0;
    stringifyMs = 0;
  };
  JSON.stringify = function (...args) {
    const t0 = performance.now();
    const out = origStringify.apply(this, args);
    stringifyMs += performance.now() - t0;
    stringifyCalls++;
    if (typeof out === 'string') {
      stringifyBytes += Buffer.byteLength(out, 'utf8');
    }
    return out;
  };

  try {
    const store = (await runner.import('/src/store/index.js')).default;
    const player = store.state.player;

    // Seed realistic 2,000-track playlist
    const bigList = Array.from({ length: 2000 }, (_, i) => 100000 + i);
    const sampleTrack = makeTracks(1)[0];

    // Attach mock Howl
    let mockSeekPos = 0;
    let mockPlaying = true;
    const mockHowl = {
      seek(v) {
        if (typeof v === 'number') mockSeekPos = v;
        return mockSeekPos;
      },
      playing() {
        return mockPlaying;
      },
      volume() {},
      pause() {
        mockPlaying = false;
      },
      play() {
        mockPlaying = true;
      },
      fade() {},
      once(ev, cb) {
        if (ev === 'fade') cb();
      },
      duration() {
        return 240;
      },
    };

    // Reset all counters after initialization
    advanceTime(2000);
    env.resetLsStats();
    resetStringify();
    env.ipcStats.miniPlayerState = 0;
    env.ipcStats.miniPlayerStateWhilePaused = 0;
    env.ipcStats.mprisProgress = 0;
    env.ipcStats.playerEvents = 0;

    // 1. Simulate track switch + playlist load (like replacePlaylist -> _replaceCurrentTrack)
    player._howler = mockHowl;
    player.list = bigList;
    player.current = 42;
    player._playlistSource = { type: 'playlist', id: 42 };
    player._currentTrack = sampleTrack;
    player._enabled = true;
    player._buffering = true;
    player._buffering = false;
    player._lastReplaceId = sampleTrack.id;
    player._lastReplaceAt = virtualNow;
    player._replaceTrackNonce = 1;
    env.setMockPlaying(true);
    player._playing = true;

    // 2. Simulate 10 rapid volume slider drag steps over 500ms
    for (let i = 1; i <= 10; i++) {
      player.volume = Number((0.1 * i).toFixed(2));
      advanceTime(50);
    }

    // 3. Simulate 60 seconds of active playback (1 tick/sec)
    const tickInterval = env.capturedIntervals.find(
      e => !e.cleared && e.ms === 1000
    );
    for (let sec = 1; sec <= 60; sec++) {
      mockSeekPos = sec;
      advanceTime(1000);
      tickInterval?.fn();
    }

    // 4. Simulate 5 non-settings/non-data Vuex mutations (toasts, title, liked update)
    store.commit('updateTitle', 'Track 1 - Oto');
    store.commit('updateToast', { show: true, text: 'Added', timer: null });
    store.commit('updateToast', { show: false, text: '', timer: null });
    store.commit('updateLikedXXX', { name: 'albums', data: [] });
    store.commit('updateLocalMusic', { folders: [], tracks: [] });

    // 5. Simulate pause + 30 seconds while paused
    mockPlaying = false;
    env.setMockPlaying(false);
    player.pause();
    for (let sec = 1; sec <= 30; sec++) {
      advanceTime(1000);
      tickInterval?.fn();
    }
    const pausedTicksIpcBeforeVol = env.ipcStats.miniPlayerStateWhilePaused;

    // 5b. Verify volume change while paused still syncs to Mini/MPRIS (coalesced)
    player.volume = 0.55;
    advanceTime(150);
    const pausedVolumeSynced =
      env.ipcStats.lastMiniPayload?.volume === 0.55 &&
      env.ipcStats.miniPlayerStateWhilePaused === pausedTicksIpcBeforeVol + 1;
    // Restore volume to 1 before flush check
    player.volume = 1;
    advanceTime(150);

    // 6. Dirty structural tweak immediately before beforeunload (without waiting for debounce)
    player.repeatMode = 'on';
    env.window.dispatchEvent(new env.window.Event('beforeunload'));
    const savedImmediatelyOnUnload = JSON.parse(
      globalThis.localStorage.getItem('player') || '{}'
    );
    const unloadFlushedSync = savedImmediatelyOnUnload._repeatMode === 'on';
    advanceTime(1500);

    // Verify persistence correctness after flush
    const savedPlayer = JSON.parse(globalThis.localStorage.getItem('player') || '{}');
    const savedTime = Number(globalThis.localStorage.getItem('playerCurrentTrackTime') || 0);
    const persistedCorrectly =
      savedPlayer._current === 42 &&
      savedPlayer._volume === 1 &&
      savedPlayer._repeatMode === 'on' &&
      savedPlayer._list?.length === 2000 &&
      savedPlayer._currentTrack?.id === sampleTrack.id &&
      savedTime === 60 &&
      unloadFlushedSync &&
      pausedVolumeSynced;

    return {
      totalLocalStorageSetItem: env.lsStats.totalSetItem,
      byKey: { ...env.lsStats.byKey },
      localStorageBytes: env.lsStats.totalBytes,
      stringifyCalls,
      stringifyBytes,
      stringifyMs: Number(stringifyMs.toFixed(2)),
      miniPlayerStateIpc: env.ipcStats.miniPlayerState,
      miniPlayerStateWhilePaused: pausedTicksIpcBeforeVol,
      pausedVolumeSynced,
      unloadFlushedSync,
      persistedCorrectly,
    };
  } finally {
    JSON.stringify = origStringify;
    globalThis.setTimeout = origSetTimeout;
    globalThis.clearTimeout = origClearTimeout;
    env.window.setTimeout = origSetTimeout;
    env.window.clearTimeout = origClearTimeout;
    Date.now = origDateNow;
  }
}

async function benchUserRecord(runner, env, { createStore }) {
  const actions = (await runner.import('/src/store/actions.js')).default;
  const mutations = (await runner.import('/src/store/mutations.js')).default;

  const makeTestStore = () =>
    createStore({
      state: () => ({
        data: { user: { userId: 1 } },
        liked: {
          songs: [],
          playHistory: { allData: [], weekData: [] },
        },
        player: { sendSelfToIpcMain() {} },
      }),
      mutations,
      actions,
    });

  // Case A: 5 concurrent fetchPlayHistory dispatches (cold cache / startup race)
  env.ipcStats.userRecordCalls = 0;
  const storeA = makeTestStore();
  await Promise.all([
    storeA.dispatch('fetchPlayHistory'),
    storeA.dispatch('fetchPlayHistory'),
    storeA.dispatch('fetchPlayHistory'),
    storeA.dispatch('fetchPlayHistory'),
    storeA.dispatch('fetchPlayHistory'),
  ]);
  const concurrent5Calls = env.ipcStats.userRecordCalls;
  const allDataLen = storeA.state.liked.playHistory.allData?.length || 0;
  const weekDataLen = storeA.state.liked.playHistory.weekData?.length || 0;
  const playCountPreserved =
    storeA.state.liked.playHistory.allData?.[0]?.playCount === 50;

  // Case B: Immediate follow-up within TTL
  const callsBeforeTtl = env.ipcStats.userRecordCalls;
  await storeA.dispatch('fetchPlayHistory');
  const withinTtlExtraCalls = env.ipcStats.userRecordCalls - callsBeforeTtl;

  // Case C: Fresh single fetch after TTL expires (advance Date.now by 65s)
  const origNow = Date.now;
  Date.now = () => origNow() + 65_000;
  let singleFreshCalls = 0;
  try {
    const beforeSingle = env.ipcStats.userRecordCalls;
    await storeA.dispatch('fetchPlayHistory');
    singleFreshCalls = env.ipcStats.userRecordCalls - beforeSingle;
  } finally {
    Date.now = origNow;
  }

  return {
    concurrent5Calls,
    singleFreshCalls,
    withinTtlExtraCalls,
    allDataLen,
    weekDataLen,
    playCountPreserved,
  };
}

async function benchCoverUrls(runner, env) {
  const filters = await runner.import('/src/utils/filters.js');
  const { resizeImage, withCoverWidth } = filters;

  const origTauri = env.window.__TAURI__;
  const origInternals = env.window.__TAURI_INTERNALS__;

  // Linux/macOS Tauri custom protocol (`otocover://localhost/...`)
  env.window.__TAURI__ = { core: {} };
  env.window.__TAURI_INTERNALS__ = {
    convertFileSrc: (filePath, protocol = 'asset') =>
      `${protocol}://localhost/${encodeURIComponent(filePath)}`,
  };
  const tauriLocal = resizeImage('otocover://localhost/abc123.jpg', 96);
  const tauriRemote = resizeImage('https://example.com/art.jpg', 256);
  const tauriNoDup = resizeImage('otocover://localhost/abc123.jpg?w=160', 96);

  // Windows WebView2 Tauri custom protocol (`http://otocover.localhost/...`)
  env.window.__TAURI_INTERNALS__ = {
    convertFileSrc: (filePath, protocol = 'asset') =>
      `http://${protocol}.localhost/${encodeURIComponent(filePath)}`,
  };
  const winLocal = resizeImage('otocover://localhost/abc123.jpg', 96);
  const winRemote = resizeImage('https://example.com/art.jpg', 256);
  const winIdempotent = resizeImage(winRemote, 512);

  env.window.__TAURI__ = undefined;
  env.window.__TAURI_INTERNALS__ = undefined;
  const webLocal = resizeImage('otocover://localhost/abc123.jpg', 96);
  const webAlreadyRewritten = resizeImage('/__oto/cover/abc123.jpg', 256);
  const webStatic = resizeImage('/img/cover-blank.svg', 96);
  const webData = resizeImage('data:image/png;base64,AAAA', 96);
  env.window.__TAURI__ = origTauri;
  env.window.__TAURI_INTERNALS__ = origInternals;

  return {
    hasWithCoverWidthHelper: typeof withCoverWidth === 'function',
    tauriLocal,
    tauriRemote,
    tauriNoDup,
    winLocal,
    winRemote,
    winIdempotent,
    webLocal,
    webAlreadyRewritten,
    webStatic,
    webData,
  };
}

async function benchCssBundle() {
  await viteBuild({
    root: ROOT,
    logLevel: 'silent',
  });
  const assetsDir = path.join(ROOT, 'dist', 'assets');
  const cssFiles = readdirSync(assetsDir)
    .filter(f => f.endsWith('.css'))
    .sort();
  let totalRawBytes = 0;
  let totalGzipBytes = 0;
  const breakdown = {};
  for (const file of cssFiles) {
    const buf = readFileSync(path.join(assetsDir, file));
    const gz = gzipSync(buf);
    totalRawBytes += buf.length;
    totalGzipBytes += gz.length;
    const base = file.replace(/-[A-Za-z0-9_-]+\.css$/, '.css');
    breakdown[base] = { raw: buf.length, gzip: gz.length };
  }
  return {
    fileCount: cssFiles.length,
    totalRawBytes,
    totalGzipBytes,
    mainCssRaw: breakdown['main.css']?.raw ?? 0,
    miniCssRaw: breakdown['mini.css']?.raw ?? 0,
    trackListCssRaw: breakdown['TrackList.css']?.raw ?? 0,
  };
}

async function main() {
  const env = setupDomGlobals();
  // Import Vue, Vuex, and @vitejs/plugin-vue AFTER JSDOM globals exist
  // so @vue/runtime-dom binds to JSDOM's document.
  const { createApp, h, nextTick, ref } = await import('vue');
  const { createStore } = await import('vuex');
  const { default: vuePlugin } = await import('@vitejs/plugin-vue');
  // Force Vue SFCs to compile client-side render() functions (not ssrRender) while
  // executing inside Vite's RunnableDevEnvironment (ssr) + JSDOM.
  const clientVuePlugin = vuePlugin();
  if (typeof clientVuePlugin.transform === 'function') {
    const origTransform = clientVuePlugin.transform;
    clientVuePlugin.transform = function (code, id, options) {
      return origTransform.call(this, code, id, { ...(options || {}), ssr: false });
    };
  } else if (clientVuePlugin.transform && typeof clientVuePlugin.transform.handler === 'function') {
    const origHandler = clientVuePlugin.transform.handler;
    clientVuePlugin.transform.handler = function (code, id, options) {
      return origHandler.call(this, code, id, { ...(options || {}), ssr: false });
    };
  }

  // Vite's SSR loader evaluates circular imports in strict DFS order, hitting
  // store -> Player -> filters -> locale -> store (TDZ). In the browser bundle,
  // Rollup hoists store before locale. Providing a minimal i18n stub for the
  // benchmark server avoids altering production code while keeping all real
  // store/Player/filters/TrackList modules 100% intact.
  const benchLocaleStubPlugin = {
    name: 'bench-locale-stub',
    enforce: 'pre',
    resolveId(source) {
      if (source === '@/locale' || source.endsWith('/src/locale') || source.endsWith('/src/locale/index.js')) {
        return '\0bench-locale';
      }
      if (source === 'lodash') {
        return '\0bench-lodash';
      }
    },
    load(id) {
      if (id === '\0bench-locale') {
        return `
          export const locale = { locale: 'en', t: k => k };
          export default { global: locale, install() {} };
        `;
      }
      if (id === '\0bench-lodash') {
        return `
          import _ from 'lodash/lodash.js';
          export const isNil = _.isNil;
          export const shuffle = _.shuffle;
          export const cloneDeep = _.cloneDeep;
          export const groupBy = _.groupBy;
          export const toPairs = _.toPairs;
          export const sortBy = _.sortBy;
          export default _;
        `;
      }
    },
  };

  const server = await createServer({
    root: ROOT,
    configFile: false,
    logLevel: 'error',
    plugins: [benchLocaleStubPlugin, clientVuePlugin],
    resolve: {
      alias: {
        '@': path.resolve(ROOT, 'src'),
      },
    },
    css: {
      preprocessorOptions: {
        scss: {
          silenceDeprecations: ['legacy-js-api'],
        },
      },
    },
    define: {
      'process.platform': JSON.stringify('linux'),
      'process.env': JSON.stringify({
        IS_ELECTRON: true,
        IS_TAURI: true,
        VUE_APP_NETEASE_API_URL: '/api',
        VUE_APP_ELECTRON_API_URL: '/api',
      }),
    },
    optimizeDeps: { noDiscovery: true },
    ssr: {
      external: ['vue', 'vuex', 'vue-router', 'dayjs', 'nprogress', 'color', 'change-case', 'lodash/lodash.js', 'lodash/shuffle', 'lodash/cloneDeep'],
      noExternal: ['lodash'],
    },
    server: { middlewareMode: true, hmr: false, watch: null },
    appType: 'custom',
  });
  const runner = {
    import: id => server.ssrLoadModule(id),
    close: async () => {},
  };

  try {
    // Match src/main.js import order so store initializes before locale/filters
    await runner.import('/src/store/index.js');
    const trackList = await benchTrackList(runner, env, { createApp, h, nextTick, ref, createStore });
    const persistence = await benchPlaybackPersistence(runner, env);
    const userRecord = await benchUserRecord(runner, env, { createStore });
    const coverUrls = await benchCoverUrls(runner, env);
    const cssBundle = await benchCssBundle();

    const report = {
      trackList,
      persistence,
      userRecord,
      coverUrls,
      cssBundle,
    };

    console.log('\n=== Track D Frontend Benchmark Report ===');
    console.log(JSON.stringify(report, null, 2));

    // Strict correctness assertions (fail fast on any functional regression)
    const failures = [];
    if (!trackList.playingHighlighted) failures.push('playing track not highlighted at scrolled mid-list');
    if (!trackList.selectionOk) failures.push('multi-select / Ctrl+click / Shift+click / Ctrl+A / Esc failed');
    if (!trackList.contextMenuOk) failures.push('context menu index/track mismatch at scrolled position');
    if (trackList.shrunkWhileScrolledMounted <= 0) {
      failures.push('list-shrink while scrolled past new height rendered 0 items');
    }
    if (trackList.smallListCount !== 12) failures.push(`small list count expected 12, got ${trackList.smallListCount}`);
    if (!persistence.pausedVolumeSynced) failures.push('volume change while paused did not sync to Mini/MPRIS');
    if (!persistence.persistedCorrectly) failures.push('player persistence or sync beforeunload flush failed');
    if (userRecord.allDataLen !== 20 || userRecord.weekDataLen !== 20 || !userRecord.playCountPreserved) {
      failures.push('playHistory data/playCount mismatch');
    }
    if (coverUrls.webStatic !== '/img/cover-blank.svg' || coverUrls.webData !== 'data:image/png;base64,AAAA') {
      failures.push('resizeImage mutated static/data URL');
    }
    if (
      coverUrls.winLocal !== 'http://otocover.localhost/abc123.jpg?w=96' ||
      coverUrls.winRemote !==
        'http://otocover.localhost/remote?url=https%3A%2F%2Fexample.com%2Fart.jpg&w=256' ||
      coverUrls.winIdempotent !== coverUrls.winRemote
    ) {
      failures.push(
        `Windows WebView2 cover URL rewrite mismatch: ${JSON.stringify({
          winLocal: coverUrls.winLocal,
          winRemote: coverUrls.winRemote,
          winIdempotent: coverUrls.winIdempotent,
        })}`
      );
    }
    if (failures.length > 0) {
      console.error('ASSERTION FAILURES:', failures);
      process.exitCode = 1;
    }
  } finally {
    env.restoreIntervals();
    await runner.close();
    await server.close();
    env.dom.window.close();
  }
}

main().catch(err => {
  console.error('[bench-track-d-frontend] FAILED:', err);
  process.exit(1);
});
