/**
 * Standalone Cassette v2 — Dual Audio Engine Adapter:
 * - Desktop Tauri (`isTauriEnv() === true`): Native Rust (`rodio` + `symphonia`)
 * - LAN / Mobile Web Host (`isTauriEnv() === false`): HTML5 `<audio playsinline>` with iOS Safari gesture unlock
 */
import { isTauriEnv, tauriInvoke, tauriListen } from '@/tauriBridge';

let activeInstance = null;
let nextHowlId = 1;
let listenersInitialized = false;
let sharedWebAudio = null;
let webAudioUnlocked = false;
let isSwitchingWebSrc = false;

function isSameInstance(a, b) {
  return Boolean(a && b && a._id === b._id);
}

function sameAudioSrc(audioEl, targetSrc) {
  if (!audioEl || !audioEl.src || !targetSrc) return false;
  try {
    return (
      new URL(audioEl.src, window.location.href).href ===
      new URL(targetSrc, window.location.href).href
    );
  } catch {
    return audioEl.src.endsWith(targetSrc);
  }
}

function isActiveLoadedWebAudio(el) {
  return Boolean(
    activeInstance &&
      !isTauriEnv() &&
      activeInstance._loaded &&
      sameAudioSrc(el, activeInstance._src)
  );
}

function getSharedWebAudio() {
  if (typeof window === 'undefined') return null;
  if (!sharedWebAudio) {
    const el = document.createElement('audio');
    el.preload = 'auto';
    el.setAttribute('playsinline', 'true');
    el.setAttribute('webkit-playsinline', 'true');
    el.style.display = 'none';
    if (document.body) {
      document.body.appendChild(el);
    } else {
      window.addEventListener(
        'DOMContentLoaded',
        () => {
          if (!el.parentNode && document.body) {
            document.body.appendChild(el);
          }
        },
        { once: true }
      );
    }

    el.addEventListener('loadedmetadata', () => {
      if (!isActiveLoadedWebAudio(el)) return;
      if (Number.isFinite(el.duration) && el.duration > 0) {
        activeInstance._duration = el.duration;
      }
      if (
        typeof activeInstance._pendingSeek === 'number' &&
        Number.isFinite(activeInstance._pendingSeek) &&
        activeInstance._pendingSeek > 0
      ) {
        const target = activeInstance._pendingSeek;
        activeInstance._pendingSeek = null;
        try {
          el.currentTime =
            activeInstance._duration > 0
              ? Math.min(target, Math.max(0, activeInstance._duration - 0.5))
              : target;
          activeInstance._position = el.currentTime;
        } catch {}
      }
      activeInstance._emit('load', activeInstance._duration);
    });

    el.addEventListener('durationchange', () => {
      if (!isActiveLoadedWebAudio(el)) return;
      if (Number.isFinite(el.duration) && el.duration > 0) {
        activeInstance._duration = el.duration;
        activeInstance._emit('load', activeInstance._duration);
      }
    });

    el.addEventListener('play', () => {
      if (!isActiveLoadedWebAudio(el) || el.muted) return;
      webAudioUnlocked = true;
      const wasPlaying = activeInstance._playing;
      activeInstance._playing = true;
      if (!wasPlaying || activeInstance._pendingPlayEmit) {
        activeInstance._pendingPlayEmit = false;
        activeInstance._emit('play');
      }
    });

    el.addEventListener('playing', () => {
      if (!isActiveLoadedWebAudio(el) || el.muted) return;
      webAudioUnlocked = true;
      if (Number.isFinite(el.duration) && el.duration > 0) {
        activeInstance._duration = el.duration;
      }
      if (Number.isFinite(el.currentTime)) {
        activeInstance._position = el.currentTime;
      }
      const wasPlaying = activeInstance._playing;
      activeInstance._playing = true;
      if (!wasPlaying || activeInstance._pendingPlayEmit) {
        activeInstance._pendingPlayEmit = false;
        activeInstance._emit('play');
      }
      activeInstance._emit('load', activeInstance._duration);
    });

    el.addEventListener('pause', () => {
      if (!isActiveLoadedWebAudio(el) || el.muted || isSwitchingWebSrc) {
        return;
      }
      // Ignore stale pause events if playback has already resumed synchronously,
      // or the natural pause emitted right before `ended`.
      if (!el.paused || el.ended) return;
      if (Number.isFinite(el.currentTime)) {
        activeInstance._position = el.currentTime;
      }
      const wasPlaying = activeInstance._playing;
      activeInstance._playing = false;
      activeInstance._pendingPlayEmit = false;
      if (wasPlaying) {
        activeInstance._emit('pause');
      }
    });

    el.addEventListener('timeupdate', () => {
      if (!isActiveLoadedWebAudio(el)) return;
      if (Number.isFinite(el.currentTime)) {
        activeInstance._position = el.currentTime;
      }
    });

    el.addEventListener('ended', () => {
      if (!isActiveLoadedWebAudio(el)) return;
      activeInstance._playing = false;
      activeInstance._pendingPlayEmit = false;
      activeInstance._emit('end');
    });

    el.addEventListener('error', () => {
      if (!isActiveLoadedWebAudio(el) || !activeInstance._src || isSwitchingWebSrc) {
        return;
      }
      const code = el.error?.code || 0;
      // MEDIA_ERR_ABORTED (1): user/source swap aborted loading — not a fatal error
      if (code === 1) return;
      activeInstance._playing = false;
      activeInstance._pendingPlayEmit = false;
      const errMsg = el.error?.message || `MediaError code ${code}`;
      // MEDIA_ERR_NETWORK (2): common when iOS wakes from sleep / switches Wi-Fi.
      // Keep the current track armed instead of skipping through the whole queue.
      if (code === 2) {
        activeInstance._emit('playblocked', code, errMsg);
        return;
      }
      activeInstance._emit('playerror', code, errMsg);
    });

    sharedWebAudio = el;

    // Unlock audio element on first user interaction for iOS Safari async yt-dlp resolution
    const unlockHandler = () => {
      if (webAudioUnlocked || !sharedWebAudio) return;
      // If a track is already playing, audio is already unlocked.
      if (!sharedWebAudio.paused && !sharedWebAudio.muted) {
        webAudioUnlocked = true;
        window.removeEventListener('touchstart', unlockHandler, true);
        window.removeEventListener('pointerdown', unlockHandler, true);
        window.removeEventListener('click', unlockHandler, true);
        return;
      }
      if (!sharedWebAudio.src) return;
      try {
        sharedWebAudio.muted = true;
        const p = sharedWebAudio.play();
        if (p && typeof p.then === 'function') {
          p.then(() => {
            webAudioUnlocked = true;
            if (!activeInstance || !activeInstance._playing) {
              sharedWebAudio.pause();
            }
            sharedWebAudio.muted = false;
            window.removeEventListener('touchstart', unlockHandler, true);
            window.removeEventListener('pointerdown', unlockHandler, true);
            window.removeEventListener('click', unlockHandler, true);
          }).catch(() => {
            sharedWebAudio.muted = false;
          });
        } else {
          webAudioUnlocked = true;
          sharedWebAudio.muted = false;
          window.removeEventListener('touchstart', unlockHandler, true);
          window.removeEventListener('pointerdown', unlockHandler, true);
          window.removeEventListener('click', unlockHandler, true);
        }
      } catch {
        sharedWebAudio.muted = false;
      }
    };

    window.addEventListener('touchstart', unlockHandler, true);
    window.addEventListener('pointerdown', unlockHandler, true);
    window.addEventListener('click', unlockHandler, true);
  }
  return sharedWebAudio;
}

function ensureGlobalListeners() {
  if (listenersInitialized) return;
  listenersInitialized = true;

  if (!isTauriEnv()) {
    getSharedWebAudio();
    return;
  }

  tauriListen('audio:state', payload => {
    if (!activeInstance || !payload) return;
    if (typeof payload.position === 'number') {
      activeInstance._position = payload.position;
    }
  });

  tauriListen('audio:ended', () => {
    if (!activeInstance) return;
    activeInstance._playing = false;
    activeInstance._emit('end');
  });

  tauriListen('audio:error', payload => {
    if (!activeInstance) return;
    activeInstance._playing = false;
    activeInstance._emit('playerror', payload?.message || 'Audio error');
  });
}

export const Howler = {
  unload(keepWebAudioActive = false) {
    if (activeInstance) {
      activeInstance.unload(keepWebAudioActive);
      activeInstance = null;
    } else if (isTauriEnv()) {
      tauriInvoke('audio_stop').catch(() => {});
    } else if (sharedWebAudio && !keepWebAudioActive) {
      try {
        sharedWebAudio.pause();
        sharedWebAudio.removeAttribute('src');
        sharedWebAudio.load();
      } catch {}
    }
  },
};

export class Howl {
  constructor(options = {}) {
    ensureGlobalListeners();
    // Prevent Vue 3 reactive() from wrapping Howl in a Proxy when assigned
    // to store.state.player._howler, which previously broke `activeInstance !== this`.
    Object.defineProperty(this, '__v_skip', { value: true, enumerable: false });
    this._id = nextHowlId++;
    this._src = Array.isArray(options.src) ? options.src[0] : options.src;
    this._playing = false;
    this._position = 0;
    this._duration = 0;
    this._pendingSeek = null;
    this._pendingPlayEmit = false;
    this._volume = typeof options.volume === 'number' ? options.volume : 1;
    this._loaded = false;
    this._fadeTimer = null;
    this._handlers = {
      end: [],
      load: [],
      play: [],
      pause: [],
      fade: [],
      playerror: [],
      loaderror: [],
      playblocked: [],
    };
    this._sounds = [];

    if (typeof options.onend === 'function') {
      this._handlers.end.push({ fn: options.onend, once: false });
    }

    activeInstance = this;
  }

  _clearFadeTimer() {
    if (this._fadeTimer !== null) {
      clearTimeout(this._fadeTimer);
      this._fadeTimer = null;
    }
    this._handlers.fade = [];
  }

  _emit(event, ...args) {
    const list = this._handlers[event];
    if (!list || list.length === 0) return;
    const remaining = [];
    for (const item of list) {
      try {
        item.fn(...args);
      } catch (e) {
        console.error(`[rustAudio] handler error on ${event}:`, e);
      }
      if (!item.once) remaining.push(item);
    }
    this._handlers[event] = remaining;
  }

  on(event, fn) {
    if (this._handlers[event] && typeof fn === 'function') {
      this._handlers[event].push({ fn, once: false });
    }
    return this;
  }

  once(event, fn) {
    if (this._handlers[event] && typeof fn === 'function') {
      this._handlers[event].push({ fn, once: true });
    }
    return this;
  }

  play() {
    if (!this._src) return;
    this._clearFadeTimer();
    this._playing = true;
    const isFirstLoad = !this._loaded;
    this._loaded = true;

    if (!isTauriEnv()) {
      const audio = getSharedWebAudio();
      if (!audio) return;
      this._pendingPlayEmit = true;
      try {
        audio.muted = false;
        audio.volume = this._volume;
      } catch {}
      const sameSrc = sameAudioSrc(audio, this._src);
      const needsReload =
        Boolean(audio.error) ||
        audio.networkState === 3; // HTMLMediaElement.NETWORK_NO_SOURCE
      if (!sameSrc || needsReload) {
        if (this._position > 0) {
          this._pendingSeek = this._position;
        }
        try {
          isSwitchingWebSrc = true;
          audio.src = this._src;
          if (needsReload && sameSrc) {
            audio.load();
          }
          if (this._position > 0 && audio.readyState >= 1) {
            try {
              audio.currentTime = this._position;
              this._pendingSeek = null;
            } catch {}
          }
        } finally {
          isSwitchingWebSrc = false;
        }
      } else if (isFirstLoad) {
        try {
          audio.currentTime = this._position > 0 ? this._position : 0;
          this._pendingSeek = null;
        } catch {
          if (this._position > 0) {
            this._pendingSeek = this._position;
          }
          try {
            isSwitchingWebSrc = true;
            audio.src = this._src;
          } finally {
            isSwitchingWebSrc = false;
          }
        }
      }
      const p = audio.play();
      if (p && typeof p.then === 'function') {
        p.then(() => {
          if (!isSameInstance(activeInstance, this)) return;
          webAudioUnlocked = true;
          if (!audio.paused) {
            this._playing = true;
          }
          if (this._pendingPlayEmit) {
            this._pendingPlayEmit = false;
            this._emit('play');
          }
        }).catch(err => {
          if (!isSameInstance(activeInstance, this)) return;
          this._pendingPlayEmit = false;
          if (err?.name === 'AbortError') return;
          this._playing = false;
          if (err?.name === 'NotAllowedError') {
            // iOS audio session interruption / autoplay policy: keep <audio> armed
            // so lock-screen / Control Center or next tap can resume immediately.
            console.warn('[webAudio] play blocked by browser policy:', err);
            this._emit('playblocked', 0, err?.message || 'NotAllowedError');
            return;
          }
          console.error('[webAudio] play failed:', err);
          this._emit('loaderror', 0, err?.message || String(err));
        });
      } else if (this._pendingPlayEmit) {
        this._pendingPlayEmit = false;
        this._emit('play');
      }
      return;
    }

    const promise = isFirstLoad
      ? tauriInvoke('audio_load', {
          path: this._src,
          autoplay: true,
          volume: this._volume,
        })
      : tauriInvoke('audio_play');

    promise
      .then(() => {
        if (!isSameInstance(activeInstance, this)) return;
        this._playing = true;
        this._emit('play');
      })
      .catch(err => {
        if (!isSameInstance(activeInstance, this)) return;
        this._playing = false;
        console.error('[rustAudio] play failed:', err);
        this._emit('loaderror', 0, err?.message || String(err));
      });
  }

  pause() {
    this._clearFadeTimer();
    this._playing = false;
    this._pendingPlayEmit = false;
    if (!isTauriEnv()) {
      sharedWebAudio?.pause();
      this._emit('pause');
      return;
    }
    tauriInvoke('audio_pause').catch(() => {});
    this._emit('pause');
  }

  stop() {
    this._clearFadeTimer();
    this._playing = false;
    this._pendingPlayEmit = false;
    this._pendingSeek = null;
    this._position = 0;
    if (!isTauriEnv()) {
      if (sharedWebAudio) {
        sharedWebAudio.pause();
        try {
          sharedWebAudio.currentTime = 0;
        } catch {}
      }
      return;
    }
    tauriInvoke('audio_stop').catch(() => {});
  }

  unload(keepWebAudioActive = false) {
    this._clearFadeTimer();
    this._playing = false;
    this._pendingPlayEmit = false;
    this._pendingSeek = null;
    this._loaded = false;
    if (!isTauriEnv()) {
      if (sharedWebAudio && !keepWebAudioActive) {
        sharedWebAudio.pause();
      }
      return;
    }
    tauriInvoke('audio_stop').catch(() => {});
  }

  playing() {
    if (
      !isTauriEnv() &&
      isSameInstance(activeInstance, this) &&
      sharedWebAudio
    ) {
      if (!this._loaded || !sameAudioSrc(sharedWebAudio, this._src)) {
        return this._playing;
      }
      const actuallyPlaying = !sharedWebAudio.paused && !sharedWebAudio.ended;
      this._playing = actuallyPlaying;
      return actuallyPlaying;
    }
    return this._playing;
  }

  duration() {
    if (
      !isTauriEnv() &&
      isSameInstance(activeInstance, this) &&
      sharedWebAudio &&
      this._loaded &&
      sameAudioSrc(sharedWebAudio, this._src) &&
      Number.isFinite(sharedWebAudio.duration) &&
      sharedWebAudio.duration > 0
    ) {
      this._duration = sharedWebAudio.duration;
      return sharedWebAudio.duration;
    }
    return this._duration || 0;
  }

  volume(vol) {
    if (typeof vol === 'number') {
      this._volume = Math.max(0, Math.min(1, vol));
      if (!isTauriEnv()) {
        if (sharedWebAudio) {
          try {
            sharedWebAudio.volume = this._volume;
          } catch {}
        }
        return this;
      }
      tauriInvoke('audio_set_volume', { volume: this._volume }).catch(() => {});
      return this;
    }
    return this._volume;
  }

  fade(from, to, _duration) {
    if (this._fadeTimer !== null) {
      clearTimeout(this._fadeTimer);
      this._fadeTimer = null;
    }
    this.volume(to);
    if (!isTauriEnv()) {
      this._emit('fade');
      return;
    }
    this._fadeTimer = setTimeout(() => {
      this._fadeTimer = null;
      this._emit('fade');
    }, 10);
  }

  seek(time) {
    if (typeof time === 'number' && Number.isFinite(time)) {
      this._position = Math.max(0, time);
      if (!isTauriEnv()) {
        const audio = getSharedWebAudio();
        if (audio) {
          if (!this._loaded && this._src) {
            this._loaded = true;
            try {
              isSwitchingWebSrc = true;
              audio.src = this._src;
            } finally {
              isSwitchingWebSrc = false;
            }
          }
          if (audio.readyState >= 1) {
            try {
              audio.currentTime = this._position;
              this._pendingSeek = null;
            } catch {
              this._pendingSeek = this._position;
            }
          } else {
            this._pendingSeek = this._position;
          }
        }
        return this;
      }
      if (this._loaded) {
        tauriInvoke('audio_seek', { position: this._position }).catch(() => {});
      } else {
        // Not loaded yet: load paused at target position
        this._loaded = true;
        tauriInvoke('audio_load', {
          path: this._src,
          autoplay: false,
          volume: this._volume,
        })
          .then(() => tauriInvoke('audio_seek', { position: this._position }))
          .catch(() => {});
      }
      return this;
    }
    if (!isTauriEnv() && sharedWebAudio && this._loaded) {
      if (
        typeof this._pendingSeek === 'number' &&
        sharedWebAudio.readyState < 1
      ) {
        return this._pendingSeek;
      }
      if (Number.isFinite(sharedWebAudio.currentTime)) {
        this._position = sharedWebAudio.currentTime;
      }
    }
    return this._position;
  }
}
