<template>
  <div
    class="hw-select-wrap"
    :class="[
      `hw-select-wrap--${variant}`,
      `hw-select-wrap--${surface}`,
      { 'is-open': isOpen, 'is-disabled': disabled, 'is-block': block },
    ]"
  >
    <button
      :id="id"
      ref="triggerRef"
      type="button"
      class="hw-select-trigger"
      role="combobox"
      aria-haspopup="listbox"
      :aria-expanded="String(isOpen)"
      :aria-controls="listboxId"
      :disabled="disabled"
      @click="toggleMenu"
      @keydown="onTriggerKeydown"
    >
      <span class="hw-select-label">{{ selectedLabel }}</span>
      <svg
        class="hw-select-chevron"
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
    </button>

    <Teleport to="body">
      <div
        v-if="isOpen"
        :id="listboxId"
        ref="menuRef"
        class="hw-select-menu"
        :class="`hw-select-menu--${variant}`"
        role="listbox"
        tabindex="-1"
        :style="menuStyle"
        @keydown="onTriggerKeydown"
      >
        <div
          v-for="(opt, idx) in options"
          :key="optionKey(opt, idx)"
          ref="optionRefs"
          role="option"
          class="hw-select-option"
          :class="{
            'is-selected': isSelected(opt),
            'is-highlighted': idx === highlightedIndex,
            'is-disabled': Boolean(opt.disabled),
          }"
          :aria-selected="String(isSelected(opt))"
          :aria-disabled="opt.disabled ? 'true' : undefined"
          @mouseenter="!opt.disabled && (highlightedIndex = idx)"
          @mousedown.prevent
          @click="selectOption(opt)"
        >
          <span class="hw-select-option-label">{{ opt.label }}</span>
          <svg
            v-if="isSelected(opt)"
            class="hw-select-check"
            viewBox="0 0 12 12"
            width="12"
            height="12"
            fill="none"
            aria-hidden="true"
          >
            <path
              d="M2.5 6.25L4.85 8.6L9.5 3.65"
              stroke="currentColor"
              stroke-width="1.75"
              stroke-linecap="round"
              stroke-linejoin="round"
            />
          </svg>
        </div>
      </div>
    </Teleport>
  </div>
</template>

<script>
let uidCounter = 0;

export default {
  name: 'HwSelect',
  props: {
    modelValue: {
      type: [String, Number, Boolean, Object],
      default: null,
    },
    options: {
      type: Array,
      required: true,
    },
    id: {
      type: String,
      default: undefined,
    },
    disabled: {
      type: Boolean,
      default: false,
    },
    variant: {
      type: String,
      default: 'mono', // 'mono' | 'sans'
    },
    surface: {
      type: String,
      default: 'elev', // 'elev' | 'base'
    },
    block: {
      type: Boolean,
      default: false,
    },
  },
  emits: ['update:modelValue', 'change'],
  data() {
    uidCounter += 1;
    return {
      isOpen: false,
      highlightedIndex: -1,
      listboxId: `hw-select-listbox-${uidCounter}`,
      menuStyle: {
        top: '0px',
        left: '0px',
        minWidth: '160px',
      },
    };
  },
  computed: {
    selectedIndex() {
      return this.options.findIndex(opt => opt.value === this.modelValue);
    },
    selectedLabel() {
      const idx = this.selectedIndex;
      if (idx >= 0) return this.options[idx].label;
      return this.options[0]?.label ?? '';
    },
  },
  watch: {
    disabled(val) {
      if (val && this.isOpen) {
        this.closeMenu(false);
      }
    },
  },
  beforeUnmount() {
    this.unbindGlobalListeners();
  },
  methods: {
    optionKey(opt, idx) {
      const t = typeof opt.value;
      if (t === 'string' || t === 'number' || t === 'boolean') {
        return `${t}:${String(opt.value)}`;
      }
      return `idx:${idx}`;
    },
    isSelected(opt) {
      return opt.value === this.modelValue;
    },
    toggleMenu() {
      if (this.disabled) return;
      if (this.isOpen) {
        this.closeMenu(true);
      } else {
        this.openMenu();
      }
    },
    openMenu(initialIndex) {
      if (this.disabled || this.options.length === 0) return;
      this.isOpen = true;
      if (typeof initialIndex === 'number' && initialIndex >= 0) {
        this.highlightedIndex = initialIndex;
      } else if (this.selectedIndex >= 0) {
        this.highlightedIndex = this.selectedIndex;
      } else {
        this.highlightedIndex = this.firstEnabledIndex();
      }
      this.updatePosition();
      this.bindGlobalListeners();
      this.$nextTick(() => {
        this.updatePosition();
        this.scrollHighlightedIntoView();
      });
    },
    closeMenu(restoreFocus = false) {
      if (!this.isOpen) return;
      this.isOpen = false;
      this.unbindGlobalListeners();
      if (restoreFocus) {
        this.$nextTick(() => {
          this.$refs.triggerRef?.focus();
        });
      }
    },
    selectOption(opt) {
      if (!opt || opt.disabled) return;
      if (opt.value !== this.modelValue) {
        this.$emit('update:modelValue', opt.value);
        this.$emit('change', opt.value);
      }
      this.closeMenu(true);
    },
    firstEnabledIndex() {
      return this.options.findIndex(opt => !opt.disabled);
    },
    lastEnabledIndex() {
      for (let i = this.options.length - 1; i >= 0; i -= 1) {
        if (!this.options[i].disabled) return i;
      }
      return -1;
    },
    moveHighlight(step) {
      const total = this.options.length;
      if (total === 0) return;
      let idx = this.highlightedIndex;
      if (idx < 0) {
        idx = step > 0 ? -1 : total;
      }
      for (let count = 0; count < total; count += 1) {
        idx = (idx + step + total) % total;
        if (!this.options[idx].disabled) {
          this.highlightedIndex = idx;
          this.$nextTick(() => this.scrollHighlightedIntoView());
          return;
        }
      }
    },
    scrollHighlightedIntoView() {
      const refs = this.$refs.optionRefs;
      const el = Array.isArray(refs) ? refs[this.highlightedIndex] : null;
      if (el && typeof el.scrollIntoView === 'function') {
        el.scrollIntoView({ block: 'nearest' });
      }
    },
    onTriggerKeydown(e) {
      if (this.disabled) return;

      if (!this.isOpen) {
        if (e.key === 'ArrowDown' || e.key === 'Enter' || e.key === ' ') {
          e.preventDefault();
          this.openMenu();
        } else if (e.key === 'ArrowUp') {
          e.preventDefault();
          this.openMenu(
            this.selectedIndex >= 0
              ? this.selectedIndex
              : this.lastEnabledIndex()
          );
        }
        return;
      }

      switch (e.key) {
        case 'ArrowDown':
          e.preventDefault();
          this.moveHighlight(1);
          break;
        case 'ArrowUp':
          e.preventDefault();
          this.moveHighlight(-1);
          break;
        case 'Home':
          e.preventDefault();
          this.highlightedIndex = this.firstEnabledIndex();
          this.$nextTick(() => this.scrollHighlightedIntoView());
          break;
        case 'End':
          e.preventDefault();
          this.highlightedIndex = this.lastEnabledIndex();
          this.$nextTick(() => this.scrollHighlightedIntoView());
          break;
        case 'Enter':
        case ' ':
          e.preventDefault();
          if (
            this.highlightedIndex >= 0 &&
            this.options[this.highlightedIndex]
          ) {
            this.selectOption(this.options[this.highlightedIndex]);
          } else {
            this.closeMenu(true);
          }
          break;
        case 'Escape':
          e.preventDefault();
          e.stopPropagation();
          this.closeMenu(true);
          break;
        case 'Tab':
          this.closeMenu(false);
          break;
        default:
          break;
      }
    },
    updatePosition() {
      const trigger = this.$refs.triggerRef;
      if (!trigger) return;
      const rect = trigger.getBoundingClientRect();
      const menuEl = this.$refs.menuRef;
      const estimatedHeight = menuEl
        ? menuEl.offsetHeight
        : Math.min(this.options.length * 34 + 10, 260);
      const estimatedWidth = Math.max(
        rect.width,
        menuEl ? menuEl.offsetWidth : 168
      );

      // Reserve bottom 96px so dropdowns never hide behind the 88px tape deck.
      const bottomLimit = Math.max(200, window.innerHeight - 96);
      const spaceBelow = bottomLimit - rect.bottom - 6;
      const spaceAbove = rect.top - 16;

      let top = rect.bottom + 5;
      if (spaceBelow < estimatedHeight && spaceAbove > spaceBelow) {
        top = Math.max(12, rect.top - estimatedHeight - 5);
      }

      let left = rect.left;
      if (left + estimatedWidth > window.innerWidth - 16) {
        left = Math.max(16, window.innerWidth - estimatedWidth - 16);
      }

      this.menuStyle = {
        top: `${Math.round(top)}px`,
        left: `${Math.round(left)}px`,
        minWidth: `${Math.round(rect.width)}px`,
      };
    },
    onOutsidePointerDown(e) {
      const target = e.target;
      if (
        this.$refs.triggerRef?.contains(target) ||
        this.$refs.menuRef?.contains(target)
      ) {
        return;
      }
      this.closeMenu(false);
    },
    onViewportScroll(e) {
      if (this.$refs.menuRef && this.$refs.menuRef.contains(e.target)) {
        return;
      }
      this.updatePosition();
    },
    onViewportResize() {
      this.updatePosition();
    },
    bindGlobalListeners() {
      window.addEventListener('pointerdown', this.onOutsidePointerDown, true);
      window.addEventListener('scroll', this.onViewportScroll, true);
      window.addEventListener('resize', this.onViewportResize);
    },
    unbindGlobalListeners() {
      window.removeEventListener(
        'pointerdown',
        this.onOutsidePointerDown,
        true
      );
      window.removeEventListener('scroll', this.onViewportScroll, true);
      window.removeEventListener('resize', this.onViewportResize);
    },
  },
};
</script>

<style lang="scss" scoped>
.hw-select-wrap {
  display: inline-flex;
  position: relative;
  min-width: 164px;

  &.is-block {
    display: flex;
    width: 100%;
    min-width: 0;
  }
}

.hw-select-trigger {
  width: 100%;
  box-sizing: border-box;
  display: inline-flex;
  align-items: center;
  justify-content: space-between;
  gap: 12px;
  padding: 7px 11px 7px 12px;
  border-radius: 4px;
  border: 1px solid var(--housing-hairline);
  background-color: var(--housing-elev);
  color: var(--ink-strong);
  cursor: pointer;
  text-align: left;
  outline: none;
  transition: background-color var(--motion-fast) var(--ease-out),
    border-color var(--motion-fast) var(--ease-out),
    color var(--motion-fast) var(--ease-out);

  &:hover:not(:disabled) {
    background-color: oklch(25% 0.008 55);
    border-color: var(--ink-soft);

    .hw-select-chevron {
      color: var(--ink-strong);
    }
  }

  &:focus-visible {
    border-color: var(--tape-orange);

    .hw-select-chevron {
      color: var(--tape-orange);
    }
  }

  &:disabled {
    opacity: 0.45;
    cursor: not-allowed;
  }
}

.hw-select-wrap--base .hw-select-trigger {
  background-color: var(--housing-base);
  border-radius: 6px;
  padding: 9px 12px;

  &:hover:not(:disabled) {
    background-color: oklch(20% 0.007 55);
    border-color: var(--ink-soft);
  }
}

.hw-select-wrap.is-open .hw-select-trigger {
  border-color: var(--tape-orange);

  .hw-select-chevron {
    color: var(--tape-orange);
    transform: rotate(180deg);
  }
}

.hw-select-wrap--mono .hw-select-trigger {
  font-family: 'JetBrains Mono', 'IBM Plex Mono', var(--font-sans);
  font-size: 12px;
  font-weight: 500;
  letter-spacing: 0.03em;
  font-variant-numeric: tabular-nums;
}

.hw-select-wrap--sans .hw-select-trigger {
  font-family: var(--font-sans);
  font-size: 13.5px;
  font-weight: 500;
}

.hw-select-label {
  flex: 1;
  min-width: 0;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
  line-height: 1.35;
}

.hw-select-chevron {
  flex-shrink: 0;
  color: var(--ink-mid);
  transition: transform var(--motion-fast) var(--ease-out),
    color var(--motion-fast) var(--ease-out);
}
</style>

<style lang="scss">
.hw-select-menu {
  position: fixed;
  z-index: 1200;
  box-sizing: border-box;
  max-width: min(340px, calc(100vw - 32px));
  max-height: 260px;
  overflow-y: auto;
  padding: 4px;
  border-radius: 6px;
  background-color: var(--housing-elev);
  border: 1px solid var(--housing-divider);
  box-shadow: 0 12px 32px -12px oklch(10% 0.006 55 / 0.58),
    0 2px 6px -2px oklch(10% 0.006 55 / 0.34);
  user-select: none;
  outline: none;
}

.hw-select-menu--mono {
  font-family: 'JetBrains Mono', 'IBM Plex Mono', var(--font-sans);
  font-size: 12px;
  font-weight: 500;
  letter-spacing: 0.03em;
  font-variant-numeric: tabular-nums;
}

.hw-select-menu--sans {
  font-family: var(--font-sans);
  font-size: 13.5px;
  font-weight: 500;
}

.hw-select-option {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 12px;
  padding: 7px 10px;
  border-radius: 4px;
  color: var(--ink-strong);
  cursor: pointer;
  transition: background-color var(--motion-fast) var(--ease-out),
    color var(--motion-fast) var(--ease-out);

  &.is-highlighted {
    background-color: var(--housing-divider);
  }

  &.is-selected {
    background-color: var(--tape-orange-soft);
    font-weight: 600;
  }

  &.is-selected.is-highlighted {
    background-color: oklch(64% 0.18 38 / 0.26);
  }

  &.is-disabled {
    opacity: 0.4;
    cursor: not-allowed;
  }
}

.hw-select-option-label {
  flex: 1;
  min-width: 0;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
  line-height: 1.35;
}

.hw-select-check {
  flex-shrink: 0;
  color: var(--tape-orange-bright);
}
</style>
