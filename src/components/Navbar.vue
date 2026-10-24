<template>
  <div>
    <nav :class="{ 'has-custom-titlebar': hasCustomTitlebar }">
      <Win32Titlebar v-if="enableWin32Titlebar" />
      <LinuxTitlebar v-if="enableLinuxTitlebar" />
      <div class="nav-left">
        <button-icon
          class="nav-button home-button"
          :class="{ active: isHome }"
          :title="`${$t('nav.home')} (H)`"
          @click="goHome"
          ><svg-icon icon-class="home"
        /></button-icon>
        <span class="nav-divider" />
        <button-icon
          class="nav-button"
          :title="$t('nav.back')"
          @click="go('back')"
          ><svg-icon icon-class="arrow-left"
        /></button-icon>
        <button-icon
          class="nav-button forward-button"
          :title="$t('nav.forward')"
          @click="go('forward')"
          ><svg-icon icon-class="arrow-right"
        /></button-icon>
      </div>

      <div class="nav-right">
        <form
          class="search-box"
          :class="{ active: inputFocus }"
          action="."
          @submit.prevent="doSearch"
        >
          <button
            type="submit"
            class="search-submit"
            :aria-label="$t('nav.search')"
            @click="onSearchIconClick"
          >
            <svg-icon icon-class="search" />
          </button>
          <input
            ref="searchInput"
            v-model="keywords"
            type="search"
            enterkeyhint="search"
            autocapitalize="off"
            autocorrect="off"
            spellcheck="false"
            :placeholder="$t('nav.search')"
            @focus="inputFocus = true"
            @blur="inputFocus = false"
          />
          <button
            v-if="keywords"
            type="button"
            class="search-clear"
            aria-label="Clear"
            @mousedown.prevent
            @click="clearSearch"
          >
            <svg-icon icon-class="x" />
          </button>
          <span v-else-if="!inputFocus" class="search-hint mono-stamp">/</span>
        </form>
        <button-icon
          class="nav-button import-button"
          title="Import Link"
          @click="openAddFromLink"
        >
          <svg-icon icon-class="plus" />
        </button-icon>
        <button-icon
          class="nav-button settings-button"
          :class="{ active: isSettings }"
          :title="$t('library.userProfileMenu.settings')"
          @click="toSettings"
        >
          <svg-icon icon-class="settings" />
        </button-icon>
      </div>
    </nav>
  </div>
</template>

<script>
import { mapState } from 'vuex';
import 'vscode-codicons/dist/codicon.css';

import Win32Titlebar from '@/components/Win32Titlebar.vue';
import LinuxTitlebar from '@/components/LinuxTitlebar.vue';
import ButtonIcon from '@/components/ButtonIcon.vue';

export default {
  name: 'Navbar',
  components: {
    Win32Titlebar,
    LinuxTitlebar,
    ButtonIcon,
  },
  data() {
    return {
      inputFocus: false,
      keywords: '',
      enableWin32Titlebar: false,
      enableLinuxTitlebar: false,
    };
  },
  computed: {
    ...mapState(['settings', 'data', 'showLyrics']),
    hasCustomTitlebar() {
      return this.enableWin32Titlebar || this.enableLinuxTitlebar;
    },
    isHome() {
      return this.$route.name === 'library';
    },
    isSettings() {
      return this.$route.name === 'settings';
    },
  },
  created() {
    if (process.platform === 'win32') {
      this.enableWin32Titlebar = true;
    }
    if (this.$route.name === 'search' && this.$route.params.keywords) {
      this.keywords = String(this.$route.params.keywords);
    }
    window.addEventListener('keydown', this.handleGlobalKeydown);
  },
  watch: {
    '$route.params.keywords'(val) {
      if (this.$route.name === 'search' && typeof val === 'string') {
        this.keywords = val;
      }
    },
  },
  beforeUnmount() {
    window.removeEventListener('keydown', this.handleGlobalKeydown);
  },
  methods: {
    go(where) {
      if (where === 'back') this.$router.go(-1);
      else this.$router.go(1);
    },
    goHome() {
      if (this.isHome) {
        document
          .querySelector('main')
          ?.scrollTo({ top: 0, behavior: 'smooth' });
        return;
      }
      this.$router.push({ name: 'library' });
    },
    onSearchIconClick(e) {
      if (!this.keywords.trim()) {
        e.preventDefault();
        this.$refs.searchInput?.focus();
      }
    },
    clearSearch() {
      this.keywords = '';
      this.$refs.searchInput?.focus();
    },
    doSearch() {
      const kw = this.keywords.trim();
      if (!kw) return;
      this.$refs.searchInput?.blur();
      if (
        this.$route.name === 'search' &&
        this.$route.params.keywords === kw
      ) {
        return;
      }
      this.$router.push({
        name: 'search',
        params: { keywords: kw },
      });
    },
    openAddFromLink() {
      this.$store.commit('updateModal', {
        modalName: 'addFromLinkModal',
        key: 'show',
        value: true,
      });
    },
    toSettings() {
      this.$router.push({ name: 'settings' });
    },
    handleGlobalKeydown(e) {
      if (e.ctrlKey || e.metaKey || e.altKey) return;
      if (this.showLyrics) return;
      const tag = document.activeElement?.tagName;
      if (tag === 'INPUT' || tag === 'TEXTAREA') return;
      if (e.key === '/') {
        e.preventDefault();
        this.$refs.searchInput?.focus();
      } else if (e.key === 'h' || e.key === 'H') {
        e.preventDefault();
        this.goHome();
      }
    },
  },
};
</script>

<style lang="scss" scoped>
nav {
  position: fixed;
  top: 0;
  right: 0;
  left: 0;
  display: flex;
  justify-content: space-between;
  align-items: center;
  height: calc(var(--shell-top) + var(--safe-top));
  padding: var(--safe-top) calc(var(--shell-pad-x) + var(--safe-right)) 0
    calc(var(--shell-pad-x) + var(--safe-left));
  box-sizing: border-box;
  background-color: var(--housing-base);
  border-bottom: 1px solid var(--housing-hairline);
  z-index: 100;
  -webkit-app-region: drag;
}

nav.has-custom-titlebar {
  padding-top: calc(20px + var(--safe-top));
  height: calc(var(--shell-top) + 20px + var(--safe-top));
  -webkit-app-region: no-drag;
}

.nav-left,
.nav-right {
  display: flex;
  align-items: center;
}

.nav-left {
  gap: 4px;
}

.nav-button {
  -webkit-app-region: no-drag;
  width: 28px;
  height: 28px;
  border-radius: 6px;
  display: flex;
  align-items: center;
  justify-content: center;
  color: var(--ink-soft);
  transition: background-color var(--motion-fast) var(--ease-out),
    color var(--motion-fast) var(--ease-out);

  &:hover {
    background: var(--housing-elev);
    color: var(--ink-strong);
  }

  :deep(.svg-icon) {
    width: 16px;
    height: 16px;
  }
}

.home-button {
  :deep(.svg-icon) {
    width: 15px;
    height: 15px;
  }

  &.active {
    color: var(--tape-orange);

    &:hover {
      color: var(--tape-orange-bright);
      background: var(--tape-orange-soft);
    }
  }
}

.settings-button {
  &.active {
    color: var(--tape-orange);

    &:hover {
      color: var(--tape-orange-bright);
      background: var(--tape-orange-soft);
    }
  }
}

.nav-divider {
  width: 1px;
  height: 16px;
  margin: 0 4px;
  background: var(--housing-divider);
}

.nav-right {
  gap: 8px;
}

.search-box {
  display: flex;
  align-items: center;
  gap: 6px;
  height: 28px;
  padding: 0 10px;
  margin: 0;
  width: 220px;
  box-sizing: border-box;
  background: var(--housing-elev);
  border: 1px solid transparent;
  border-radius: 6px;
  -webkit-app-region: no-drag;
  transition: border-color var(--motion-fast) var(--ease-out),
    background-color var(--motion-fast) var(--ease-out);

  :deep(.svg-icon) {
    width: 13px;
    height: 13px;
    color: var(--ink-soft);
    flex-shrink: 0;
  }

  .search-submit,
  .search-clear {
    display: inline-flex;
    align-items: center;
    justify-content: center;
    padding: 0;
    margin: 0;
    border: none;
    background: transparent;
    color: var(--ink-soft);
    cursor: pointer;
    flex-shrink: 0;
    transition: color var(--motion-fast) var(--ease-out);

    &:hover :deep(.svg-icon) {
      color: var(--ink-strong);
    }
  }

  .search-submit {
    width: 18px;
    height: 18px;
  }

  .search-clear {
    width: 18px;
    height: 18px;
    border-radius: 4px;

    :deep(.svg-icon) {
      width: 12px;
      height: 12px;
    }
  }

  input {
    flex: 1;
    min-width: 0;
    border: none;
    background: transparent;
    font-size: 13px;
    font-weight: 500;
    color: var(--ink-strong);
    width: 100%;

    &::placeholder {
      color: var(--ink-soft);
      font-weight: 500;
    }

    &::-webkit-search-cancel-button,
    &::-webkit-search-decoration {
      -webkit-appearance: none;
      appearance: none;
    }
  }

  .search-hint {
    color: var(--ink-faint);
    background: var(--housing-base);
    padding: 1px 6px;
    border-radius: 3px;
    border: 1px solid var(--housing-hairline);
    font-size: 0.6875rem;
    line-height: 1;
    flex-shrink: 0;
  }

  &.active {
    background: var(--housing-elev);
    border-color: var(--housing-divider);

    :deep(.svg-icon) {
      color: var(--ink-strong);
    }
  }
}

@media (max-width: 768px), (hover: none) and (pointer: coarse) {
  .search-box .search-hint {
    display: none;
  }
}

@media (max-width: 768px) {
  nav {
    gap: 6px;
  }

  .nav-left {
    flex-shrink: 0;
    gap: 2px;
  }

  .nav-button {
    margin: 0;
    width: 36px;
    height: 36px;
    flex-shrink: 0;

    :deep(.svg-icon) {
      width: 17px;
      height: 17px;
    }
  }

  .home-button :deep(.svg-icon) {
    width: 16px;
    height: 16px;
  }

  .nav-right {
    flex: 1;
    min-width: 0;
    gap: 4px;
  }

  .search-box {
    flex: 1;
    min-width: 0;
    width: auto;
    height: 36px;
    padding: 0 8px;

    input {
      font-size: 16px;
    }

    .search-submit,
    .search-clear {
      width: 24px;
      height: 24px;
    }

    :deep(.svg-icon) {
      width: 15px;
      height: 15px;
    }
  }
}

@media (max-width: 640px) {
  .nav-divider,
  .forward-button {
    display: none;
  }
}
</style>
