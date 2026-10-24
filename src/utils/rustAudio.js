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

function isSameInstance(a, b) {
  return Boolean(a && b && a._id === b._id);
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

    el.addEventListener('timeupdate', () => {
      if (!activeInstance || isTauriEnv()) return;
      if (Number.isFinite(el.currentTime)) {
        activeInstance._position = el.currentTime;
      }
    });

    el.addEventListener('ended', () => {
      if (!activeInstance || isTauriEnv()) return;
      activeInstance._playing = false;
      activeInstance._emit('end');
    });

    el.addEventListener('error', () => {
      if (!activeInstance || isTauriEnv() || !activeInstance._src) return;
      activeInstance._playing = false;
      const errMsg = el.error?.message || `MediaError code ${el.error?.code || 0}`;
      activeInstance._emit('playerror', 0, errMsg);
    });

    sharedWebAudio = el;

    // Unlock audio element on first user interaction for iOS Safari async yt-dlp resolution
    const unlockHandler = () => {
      if (webAudioUnlocked || !sharedWebAudio) return;
      webAudioUnlocked = true;
      try {
        sharedWebAudio.muted = true;
        const p = sharedWebAudio.play();
        if (p && typeof p.then === 'function') {
          p.then(() => {
            if (!activeInstance || !activeInstance._playing) {
              sharedWebAudio.pause();
            }
            sharedWebAudio.muted = false;
          }).catch(() => {
            sharedWebAudio.muted = false;
          });
        } else {
          sharedWebAudio.muted = false;
        }
      } catch {
        sharedWebAudio.muted = false;
      }
      window.removeEventListener('touchstart', unlockHandler, true);
      window.removeEventListener('pointerdown', unlockHandler, true);
      window.removeEventListener('click', unlockHandler, true);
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
    this._volume = typeof options.volume === 'number' ? options.volume : 1;
    this._loaded = false;
    this._fadeTimer = null;
    this._handlers = {
      end: [],
      play: [],
      pause: [],
      fade: [],
      playerror: [],
      loaderror: [],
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
      try {
        audio.muted = false;
        audio.volume = this._volume;
      } catch {}
      const sameSrc = Boolean(audio.src && audio.src.endsWith(this._src));
      if (!sameSrc) {
        audio.src = this._src;
        if (this._position > 0) {
          try {
            audio.currentTime = this._position;
          } catch {}
        }
      } else if (isFirstLoad) {
        try {
          audio.currentTime = this._position > 0 ? this._position : 0;
        } catch {
          audio.src = this._src;
        }
      }
      const p = audio.play();
      if (p && typeof p.then === 'function') {
        p.then(() => {
          if (!isSameInstance(activeInstance, this)) return;
          this._playing = true;
          this._emit('play');
        }).catch(err => {
          if (!isSameInstance(activeInstance, this)) return;
          if (err?.name === 'AbortError') return;
          this._playing = false;
          console.error('[webAudio] play failed:', err);
          this._emit('loaderror', 0, err?.message || String(err));
        });
      } else {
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
    return this._playing;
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
            audio.src = this._src;
          }
          try {
            audio.currentTime = this._position;
          } catch {}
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
    if (!isTauriEnv() && sharedWebAudio && this._loaded && Number.isFinite(sharedWebAudio.currentTime)) {
      this._position = sharedWebAudio.currentTime;
    }
    return this._position;
  }
}
