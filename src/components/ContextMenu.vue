<template>
  <div ref="contextMenu" class="context-menu">
    <div
      v-if="showMenu"
      class="menu-backdrop"
      @click.stop="closeMenu"
      @contextmenu.prevent="closeMenu"
    />
    <div
      v-if="showMenu"
      ref="menu"
      class="menu"
      tabindex="-1"
      :style="{ top: top, left: left }"
      @click="closeMenu"
    >
      <slot></slot>
    </div>
  </div>
</template>

<script>
export default {
  name: 'ContextMenu',
  data() {
    return {
      showMenu: false,
      top: '0px',
      left: '0px',
    };
  },
  beforeUnmount() {
    window.removeEventListener('keydown', this.handleKeydown);
  },
  methods: {
    handleKeydown(e) {
      if (e.key === 'Escape' && this.showMenu) {
        this.closeMenu();
      }
    },
    setMenu(top, left) {
      const menuEl = this.$refs.menu;
      if (!menuEl) return;
      const vw =
        document.documentElement?.clientWidth || window.innerWidth || 375;
      const vh =
        document.documentElement?.clientHeight || window.innerHeight || 812;
      const heightOffset = 96;
      const largestHeight = Math.max(
        12,
        vh - menuEl.offsetHeight - heightOffset
      );
      const largestWidth = Math.max(12, vw - menuEl.offsetWidth - 14);
      const clampedTop = Math.min(Math.max(12, top), largestHeight);
      const clampedLeft = Math.min(Math.max(12, left), largestWidth);
      this.top = clampedTop + 'px';
      this.left = clampedLeft + 'px';
    },

    closeMenu() {
      if (!this.showMenu) return;
      this.showMenu = false;
      window.removeEventListener('keydown', this.handleKeydown);
      this.$emit('close-menu');
      this.$store.commit('enableScrolling', true);
    },

    openMenu(e) {
      let rawX = e?.clientX ?? e?.x ?? 0;
      let rawY = e?.clientY ?? e?.y ?? 0;
      if ((!rawX && !rawY) && e?.currentTarget?.getBoundingClientRect) {
        const rect = e.currentTarget.getBoundingClientRect();
        rawX = rect.right;
        rawY = rect.bottom + 4;
      } else if (
        e?.type === 'click' &&
        e?.currentTarget?.getBoundingClientRect
      ) {
        const rect = e.currentTarget.getBoundingClientRect();
        rawX = rect.left;
        rawY = rect.bottom + 4;
      }
      this.showMenu = true;
      window.addEventListener('keydown', this.handleKeydown);
      this.$nextTick(() => {
        this.$refs.menu?.focus();
        this.setMenu(rawY, rawX);
      });
      e?.preventDefault?.();
      this.$store.commit('enableScrolling', false);
    },
  },
};
</script>

<style lang="scss" scoped>
.context-menu {
  width: 100%;
  height: 100%;
  user-select: none;
}

.menu-backdrop {
  position: fixed;
  inset: 0;
  z-index: 999;
  background: transparent;
}

.menu {
  position: fixed;
  min-width: 184px;
  max-width: 280px;
  list-style: none;
  background: var(--housing-elev);
  border: 1px solid var(--housing-divider);
  border-radius: 8px;
  box-shadow: 0 12px 32px -12px oklch(0% 0 0 / 0.32),
    0 2px 4px -2px oklch(0% 0 0 / 0.18);
  padding: 6px;
  box-sizing: border-box;
  z-index: 1000;
  -webkit-app-region: no-drag;

  &:focus {
    outline: none;
  }
}

/* Slot-content styles must reach across scoped boundary with :deep(). */

.menu :deep(.item) {
  font-family: var(--font-sans);
  font-size: 13px;
  font-weight: 500;
  padding: 8px 12px;
  border-radius: 5px;
  cursor: pointer;
  color: var(--ink-strong);
  display: flex;
  align-items: center;
  gap: 8px;
  transition: background-color var(--motion-fast) var(--ease-out),
    color var(--motion-fast) var(--ease-out);

  .svg-icon {
    height: 14px;
    width: 14px;
    color: var(--ink-soft);
  }

  &:hover {
    background: var(--housing-divider);
    color: var(--ink-strong);

    .svg-icon {
      color: var(--ink-strong);
    }
  }

  &:active {
    background: var(--housing-divider);
  }
}

.menu :deep(hr) {
  margin: 4px 6px;
  height: 1px;
  background: var(--housing-divider);
  border: none;
  opacity: 0.6;
}

/* The track-preview header that some menus put at the top. */
.menu :deep(.item-info) {
  padding: 8px 10px 10px;
  display: flex;
  align-items: center;
  gap: 10px;
  color: var(--ink-strong);
  cursor: default;
  user-select: none;

  img {
    height: 44px !important;
    width: 44px !important;
    border-radius: 4px;
    object-fit: cover;
    border: 1px solid var(--housing-hairline);
    background: var(--housing-base);
    box-sizing: border-box;
    flex-shrink: 0;
  }

  .info {
    min-width: 0;
    flex: 1;
  }

  .title {
    font-size: 13px;
    font-weight: 600;
    color: var(--ink-strong);
    line-height: 1.25;
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
  }

  .subtitle {
    font-family: var(--font-mono);
    font-size: 11px;
    color: var(--ink-soft);
    letter-spacing: 0.04em;
    margin-top: 2px;
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
  }
}

@media (max-width: 640px) {
  .menu-backdrop {
    background: oklch(10% 0.008 55 / 0.55);
  }

  .menu {
    top: auto !important;
    left: calc(12px + var(--safe-left)) !important;
    right: calc(12px + var(--safe-right)) !important;
    bottom: calc(var(--shell-bottom) + var(--safe-bottom) + 10px) !important;
    width: auto;
    min-width: 0;
    max-width: none;
    max-height: calc(100dvh - var(--shell-top) - var(--shell-bottom) - 48px);
    overflow-y: auto;
    padding: 8px;
    border-radius: 10px;
  }

  .menu :deep(.item) {
    font-size: 15px;
    padding: 12px 12px;
    border-radius: 6px;
  }

  .menu :deep(.item-info) {
    padding: 8px 10px 12px;

    .title {
      font-size: 15px;
    }

    .subtitle {
      font-size: 12px;
    }
  }
}
</style>
