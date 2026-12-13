<template>
  <div id="app" :class="{ 'user-select-none': userSelectNone }">
    <Scrollbar v-show="!showLyrics" ref="scrollbar" />
    <Navbar ref="navbar" />
    <main
      ref="main"
      class="app-main"
      :style="{ overflow: enableScrolling ? 'auto' : 'hidden' }"
      @scroll="handleScroll"
    >
      <div class="main-content-flow">
        <router-view v-slot="{ Component, route }">
          <keep-alive>
            <component
              :is="Component"
              v-if="route.meta.keepAlive"
              :key="route.path"
            />
          </keep-alive>
          <component
            :is="Component"
            v-if="!route.meta.keepAlive"
            :key="route.path"
          />
        </router-view>
      </div>
    </main>
    <transition name="slide-up">
      <Player v-show="showPlayer" ref="player" />
    </transition>
    <Toast />
    <ModalAddTrackToPlaylist />
    <ModalNewPlaylist />
    <ModalAddFromLink />
    <ModalAppUpdate />
    <transition name="slide-up">
      <Lyrics v-show="showLyrics" />
    </transition>
  </div>
</template>

<script>
import ModalAddTrackToPlaylist from './components/ModalAddTrackToPlaylist.vue';
import ModalNewPlaylist from './components/ModalNewPlaylist.vue';
import ModalAddFromLink from './components/ModalAddFromLink.vue';
import ModalAppUpdate from './components/ModalAppUpdate.vue';
import Scrollbar from './components/Scrollbar.vue';
import Navbar from './components/Navbar.vue';
import Player from './components/Player.vue';
import Toast from './components/Toast.vue';
import Lyrics from './views/lyrics.vue';
import { isTauriEnv } from './tauriBridge';
import { mapState } from 'vuex';

export default {
  name: 'App',
  components: {
    Navbar,
    Player,
    Toast,
    ModalAddTrackToPlaylist,
    ModalNewPlaylist,
    ModalAddFromLink,
    ModalAppUpdate,
    Lyrics,
    Scrollbar,
  },
  provide() {
    return {
      scrollToMain: (...args) => {
        this.$refs.main?.scrollTo(...args);
      },
      restoreScrollPosition: () => {
        this.$refs.scrollbar?.restorePosition();
      },
      getMainRef: () => this.$refs.main,
      setUserSelectNone: val => {
        this.userSelectNone = val;
      },
    };
  },
  data() {
    return {
      isElectron: true,
      userSelectNone: false,
    };
  },
  computed: {
    ...mapState(['showLyrics', 'settings', 'player', 'enableScrolling']),
    isAccountLoggedIn() {
      return true;
    },
    showPlayer() {
      return true;
    },
  },
  created() {
    this.bindIpcEvents();
    window.addEventListener('keydown', this.handleKeydown);
    window.addEventListener('focus', this.handleWindowFocus);
    this.fetchData();
  },
  beforeUnmount() {
    window.removeEventListener('keydown', this.handleKeydown);
    window.removeEventListener('focus', this.handleWindowFocus);
  },
  methods: {
    handleWindowFocus() {
      this.$store.dispatch('fetchLikedPlaylist');
    },
    bindIpcEvents() {
      const api = window.electronAPI;
      if (!api) return;
      if (isTauriEnv()) {
        document.body.setAttribute('data-electron', 'yes');
        document.body.setAttribute('data-electron-os', 'linux');
      }
      if (this.settings) {
        api.send('settings', this.settings);
      }

      api.on('changeRouteTo', path => {
        this.$router.push(path);
        if (this.$store.state.showLyrics) {
          this.$store.commit('toggleLyrics');
        }
      });
      api.on('search', () => {
        this.$refs.navbar?.$refs.searchInput?.focus();
        if (this.$refs.navbar) this.$refs.navbar.inputFocus = true;
      });
      api.on('play', () => {
        this.player.playOrPause();
      });
      api.on('pause', () => {
        this.player.pause();
      });
      api.on('library:refresh', payload => {
        this.fetchData();
        if (payload?.toast) {
          this.$store.dispatch('showToast', payload.toast);
        }
        window.dispatchEvent(
          new CustomEvent('oto-library-refresh', { detail: payload || {} })
        );
      });
      api.on('playPlaylist', payload => {
        if (!payload?.playlistId) return;
        if (typeof payload.shuffle === 'boolean') {
          this.player.shuffle = payload.shuffle;
        }
        this.player.playPlaylistByID(payload.playlistId, 'first', true);
        if (payload.open) {
          this.$router.push(`/playlist/${payload.playlistId}`);
          if (this.$store.state.showLyrics) {
            this.$store.commit('toggleLyrics');
          }
        }
      });
      api.on('playTrack', payload => {
        if (payload?.trackId) {
          this.player.addTrackToPlayNext(payload.trackId, true);
        }
      });
      api.on('next', () => {
        this.player.playNextTrack();
      });
      api.on('previous', () => {
        this.player.playPrevTrack();
      });
      api.on('increaseVolume', () => {
        this.player.volume = Math.min(1, this.player.volume + 0.1);
      });
      api.on('decreaseVolume', () => {
        this.player.volume = Math.max(0, this.player.volume - 0.1);
      });
      api.on('like', () => {
        if (this.player.currentTrack?.id) {
          this.$store.dispatch('likeATrack', this.player.currentTrack.id);
        }
      });
      api.on('repeat', () => {
        this.player.switchRepeatMode();
      });
      api.on('shuffle', () => {
        this.player.switchShuffle();
      });
      api.on('routerGo', where => {
        this.$refs.navbar?.go(where);
      });
      api.on('nextUp', () => {
        this.$refs.player?.goToNextTracksPage();
      });
      api.on('setPosition', position => {
        this.player.seek(position);
      });
      api.on('setVolume', vol => {
        if (typeof vol === 'number' && Number.isFinite(vol)) {
          this.player.volume = Math.max(0, Math.min(1, vol));
        }
      });
      api.on('mini:request-lyrics', () => {
        if (this.player?.currentTrack?.id) {
          this.player._sendMiniLyrics?.(this.player.currentTrack);
        }
      });
    },
    matchShortcut(e, accelerator) {
      if (!accelerator || typeof accelerator !== 'string') return false;
      const parts = accelerator.split('+').map(p => p.trim()).filter(Boolean);
      if (!parts.length) return false;
      let wantCmdOrCtrl = false;
      let wantCtrl = false;
      let wantMeta = false;
      let wantShift = false;
      let wantAlt = false;
      let keyToken = '';

      for (const part of parts) {
        if (part === 'CommandOrControl') wantCmdOrCtrl = true;
        else if (part === 'Control' || part === 'Ctrl') wantCtrl = true;
        else if (part === 'Command' || part === 'Meta') wantMeta = true;
        else if (part === 'Shift') wantShift = true;
        else if (part === 'Alt') wantAlt = true;
        else keyToken = part;
      }

      if (wantCmdOrCtrl) {
        if (!(e.ctrlKey || e.metaKey)) return false;
      } else {
        if (Boolean(e.ctrlKey) !== wantCtrl) return false;
        if (Boolean(e.metaKey) !== wantMeta) return false;
      }
      if (Boolean(e.shiftKey) !== wantShift) return false;
      if (Boolean(e.altKey) !== wantAlt) return false;

      if (!keyToken) return false;
      let eventToken = '';
      if (e.code && e.code.startsWith('Key')) {
        eventToken = e.code.slice(3);
      } else if (e.code && e.code.startsWith('Digit')) {
        eventToken = e.code.slice(5);
      } else if (e.code === 'Space') {
        eventToken = 'Space';
      } else if (
        ['ArrowRight', 'ArrowLeft', 'ArrowUp', 'ArrowDown'].includes(e.key)
      ) {
        eventToken = e.key.replace('Arrow', '');
      } else if (/^F([1-9]|1[0-2])$/.test(e.code)) {
        eventToken = e.code;
      } else {
        eventToken = e.key;
      }
      return eventToken.toUpperCase() === keyToken.toUpperCase();
    },
    handleKeydown(e) {
      if (e.target?.closest?.('#shortcut-table')) {
        return false;
      }
      const inEditable = ['INPUT', 'TEXTAREA', 'SELECT'].includes(
        e.target?.tagName
      );
      if (e.code === 'Space' && !e.ctrlKey && !e.metaKey && !e.altKey) {
        if (inEditable) {
          return false;
        }
        e.preventDefault();
        if (e.target?.tagName === 'BUTTON') {
          e.target.blur();
        }
        if (e.repeat) return false;
        this.player.playOrPause();
        return;
      }

      if (inEditable || e.repeat) return;
      const shortcuts = this.settings?.shortcuts || [];
      const matched = shortcuts.find(s => this.matchShortcut(e, s.shortcut));
      if (!matched) return;

      e.preventDefault();
      switch (matched.id) {
        case 'play':
          this.player.playOrPause();
          break;
        case 'next':
          this.player.playNextTrack();
          break;
        case 'previous':
          this.player.playPrevTrack();
          break;
        case 'increaseVolume':
          this.player.volume = Math.min(1, Number((this.player.volume + 0.1).toFixed(2)));
          break;
        case 'decreaseVolume':
          this.player.volume = Math.max(0, Number((this.player.volume - 0.1).toFixed(2)));
          break;
        case 'like':
          if (this.player.currentTrack?.id) {
            this.$store.dispatch('likeATrack', this.player.currentTrack.id);
          }
          break;
        case 'minimize':
          window.electronAPI?.send('mini:toggle');
          break;
        default:
          break;
      }
    },
    async fetchData() {
      this.$store.dispatch('fetchLocalMusic');
      await this.$store.dispatch('fetchLikedSongs');
      this.$store.dispatch('fetchLikedSongsWithDetails');
      this.$store.dispatch('fetchLikedPlaylist');
      this.$store.dispatch('fetchLikedAlbums');
      this.$store.dispatch('fetchLikedArtists');
    },
    handleScroll() {
      this.$refs.scrollbar?.handleScroll();
    },
  },
};
</script>

<style lang="scss">
#app {
  width: 100%;
  transition: all 0.4s;
}

#app > main {
  position: fixed;
  top: 0;
  bottom: 0;
  right: 0;
  left: 0;
  overflow-y: auto;
  overflow-x: hidden;
  -webkit-overflow-scrolling: touch;
  padding: calc(var(--shell-top) + var(--safe-top))
    calc(var(--shell-pad-x) + var(--safe-right))
    calc(var(--shell-bottom) + var(--safe-bottom) + 16px)
    calc(var(--shell-pad-x) + var(--safe-left));
  box-sizing: border-box;
  scrollbar-width: none; // firefox
}

.main-content-flow {
  max-width: var(--content-max, 1140px);
  margin: 0 auto;
  width: 100%;
}

#app > main::-webkit-scrollbar {
  width: 0px;
}

.slide-up-enter-active,
.slide-up-leave-active {
  transition: transform var(--motion-slow) var(--ease-out);
}
.slide-up-enter-from,
.slide-up-leave-to {
  transform: translateY(100%);
}
</style>
