<template>
  <transition name="fade">
    <div v-show="toast.show" class="toast">{{ toast.text }}</div>
  </transition>
</template>

<script>
import { mapState } from 'vuex';

export default {
  name: 'Toast',
  computed: {
    ...mapState(['toast']),
  },
};
</script>

<style lang="scss" scoped>
.toast {
  position: fixed;
  bottom: calc(var(--shell-bottom, 88px) + var(--safe-bottom, 0px) + 16px);
  left: 50%;
  transform: translateX(-50%);
  max-width: calc(100vw - 32px);
  font-family: var(--font-mono);
  font-size: 12px;
  letter-spacing: 0.04em;
  color: var(--ink-strong);
  background: var(--housing-elev);
  box-shadow: 0 10px 28px -8px oklch(0% 0 0 / 0.4);
  border: 1px solid var(--housing-divider);
  border-radius: 6px;
  box-sizing: border-box;
  padding: 8px 16px;
  z-index: 1010;
  pointer-events: none;
}

.fade-enter-active,
.fade-leave-active {
  transition: opacity var(--motion-fast) var(--ease-out);
}
.fade-enter-from,
.fade-leave-to {
  opacity: 0;
}
</style>
