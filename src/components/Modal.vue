<template>
  <div v-show="show" class="shade" @click="clickOutside">
    <div class="modal" :style="modalStyles" @click.stop>
      <div class="header">
        <div class="title">{{ title }}</div>
        <button class="close" @click="close"
          ><svg-icon icon-class="x"
        /></button>
      </div>
      <div class="content"><slot></slot></div>
      <div v-if="showFooter" class="footer">
        <!-- <button>取消</button>
        <button class="primary">确定</button> -->
        <slot name="footer"></slot>
      </div>
    </div>
  </div>
</template>

<script>
export default {
  name: 'Modal',
  props: {
    show: Boolean,
    close: Function,
    title: {
      type: String,
      default: 'Title',
    },
    showFooter: {
      type: Boolean,
      default: true,
    },
    width: {
      type: String,
      default: '50vw',
    },
    clickOutsideHide: {
      type: Boolean,
      default: false,
    },
    minWidth: {
      type: String,
      default: 'calc(min(23rem, 100vw))',
    },
  },
  computed: {
    modalStyles() {
      return {
        width: this.width,
        minWidth: this.minWidth,
      };
    },
  },
  methods: {
    clickOutside() {
      if (this.clickOutsideHide) {
        this.close();
      }
    },
  },
};
</script>

<style lang="scss" scoped>
.shade {
  background: oklch(10% 0.008 55 / 0.68);
  color: var(--ink-strong);
  position: fixed;
  top: 0;
  bottom: 0;
  left: 0;
  right: 0;
  display: flex;
  justify-content: center;
  align-items: center;
  z-index: 1000;
}

.modal {
  background: var(--housing-elev);
  color: var(--ink-strong);
  box-shadow: 0 18px 42px -12px oklch(0% 0 0 / 0.45);
  border: 1px solid var(--housing-hairline);
  padding: 22px 0;
  border-radius: 8px;
  width: 50vw;
  margin: auto 0;
  font-size: 14px;
  z-index: 100;
  display: flex;
  flex-direction: column;
  max-height: calc(100vh - 128px - 64px);

  ::-webkit-scrollbar {
    width: 4px;
  }
  ::-webkit-scrollbar-track {
    background: transparent;
    border: unset;
    width: 0;
  }
  ::-webkit-scrollbar-thumb {
    background: var(--housing-divider);
  }
}

.content {
  overflow: auto;
  overflow-x: hidden;
  padding: 0 24px;
}

.header {
  display: flex;
  justify-content: space-between;
  align-items: center;
  margin: 0 24px 20px 24px;
  .title {
    font-weight: 600;
    font-size: 18px;
    color: var(--ink-strong);
  }
  button {
    color: var(--ink-soft);
    border-radius: 6px;
    height: 30px;
    width: 30px;
    display: flex;
    justify-content: center;
    align-items: center;
    transition: background-color var(--motion-fast) var(--ease-out),
      color var(--motion-fast) var(--ease-out);
    &:hover {
      color: var(--ink-strong);
      background: var(--housing-divider);
    }
  }
  .svg-icon {
    height: 16px;
    width: 16px;
  }
}

.footer {
  padding-top: 16px;
  margin: 16px 24px 20px 24px;
  border-top: 1px solid var(--housing-hairline);
  display: flex;
  justify-content: flex-end;
  margin-bottom: -6px;
  button {
    color: var(--ink-strong);
    background: var(--housing-base);
    border: 1px solid var(--housing-hairline);
    border-radius: 6px;
    padding: 7px 16px;
    font-size: 13px;
    font-weight: 600;
    margin-left: 12px;
    cursor: pointer;
    transition: background-color var(--motion-fast) var(--ease-out),
      color var(--motion-fast) var(--ease-out),
      transform var(--motion-fast) var(--ease-out);
    &:hover {
      background: var(--housing-divider);
    }
    &:active {
      transform: scale(0.96);
    }
  }
  button.primary {
    color: var(--tape-orange-ink);
    background: var(--tape-orange);
    border-color: var(--tape-orange);
    &:hover {
      background: var(--tape-orange-bright);
      border-color: var(--tape-orange-bright);
    }
  }
  button.block {
    width: 100%;
    margin-left: 0;
    &:active {
      transform: scale(0.98);
    }
  }
}

@media (max-width: 640px) {
  .shade {
    padding: calc(16px + var(--safe-top)) calc(14px + var(--safe-right))
      calc(16px + var(--safe-bottom)) calc(14px + var(--safe-left));
    box-sizing: border-box;
  }

  .modal {
    width: 100% !important;
    min-width: 0 !important;
    max-width: 420px;
    max-height: calc(100dvh - 48px - var(--safe-top) - var(--safe-bottom));
    padding: 18px 0;
    box-sizing: border-box;
  }

  .header {
    margin: 0 18px 16px;

    .title {
      font-size: 16px;
    }

    button {
      width: 34px;
      height: 34px;
    }
  }

  .content {
    padding: 0 18px;
  }

  .footer {
    margin: 14px 18px -2px;

    button {
      padding: 9px 16px;
      font-size: 14px;
    }
  }
}
</style>
