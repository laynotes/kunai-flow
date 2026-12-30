<script setup lang="ts">
import { nextTick, reactive, ref, watch } from 'vue'

export interface CtxItem {
  key?: string
  label?: string
  divider?: boolean
  danger?: boolean
  disabled?: boolean
  shortcut?: string
  children?: CtxItem[]
}

const props = defineProps<{ show: boolean; x: number; y: number; items: CtxItem[] }>()
const emit = defineEmits<{ (e: 'select', key: string): void }>()

const menuRef = ref<HTMLElement | null>(null)
const pos = reactive({ left: 0, top: 0 })

function clampPosition() {
  pos.left = props.x
  pos.top = props.y
  if (!props.show) return
  nextTick(() => {
    const el = menuRef.value
    if (!el) return
    const r = el.getBoundingClientRect()
    pos.left = Math.max(8, Math.min(props.x, window.innerWidth - r.width - 8))
    pos.top = Math.max(8, Math.min(props.y, window.innerHeight - r.height - 8))
  })
}

watch([() => props.show, () => props.x, () => props.y, () => props.items], clampPosition, { immediate: true })

function onItemClick(it: CtxItem) {
  if (it.disabled || it.children?.length) return
  emit('select', it.key || '')
}
</script>

<template>
  <Teleport to="body">
    <div
      v-if="show"
      ref="menuRef"
      class="kf-ctx"
      role="menu"
      :style="{ left: pos.left + 'px', top: pos.top + 'px' }"
      @click.stop
      @contextmenu.prevent
    >
      <template v-for="(it, i) in items" :key="i">
        <div v-if="it.divider" class="kf-ctx-sep" />
        <div
          v-else
          class="kf-ctx-item"
          :class="{ danger: it.danger, disabled: !!it.disabled, sub: !!it.children?.length }"
          role="menuitem"
          :aria-disabled="it.disabled ? 'true' : undefined"
          :tabindex="it.disabled ? -1 : 0"
          @click="onItemClick(it)"
          @keydown.enter.prevent="onItemClick(it)"
        >
          <span class="kf-ctx-label">{{ it.label }}</span>
          <span v-if="it.shortcut" class="kf-ctx-shortcut kf-mono">{{ it.shortcut }}</span>
          <span v-else-if="it.children?.length" class="kf-ctx-arrow">▸</span>
          <div v-if="it.children?.length" class="kf-ctx-sub">
            <div
              v-for="(c, j) in it.children"
              :key="j"
              class="kf-ctx-item"
              :class="{ danger: c.danger, disabled: !!c.disabled }"
              role="menuitem"
              :aria-disabled="c.disabled ? 'true' : undefined"
              :tabindex="c.disabled ? -1 : 0"
              @click.stop="onItemClick(c)"
              @keydown.enter.prevent="onItemClick(c)"
            >
              <span class="kf-ctx-label">{{ c.label }}</span>
              <span v-if="c.shortcut" class="kf-ctx-shortcut kf-mono">{{ c.shortcut }}</span>
            </div>
          </div>
        </div>
      </template>
    </div>
  </Teleport>
</template>

<style>
.kf-ctx {
  position: fixed;
  z-index: 3200;
  min-width: 172px;
  max-width: 280px;
  max-height: calc(100vh - 16px);
  overflow-y: auto;
  background: var(--kf-elevated);
  border: 1px solid var(--kf-border-strong);
  border-radius: var(--kf-radius-sm);
  box-shadow: var(--kf-shadow-overlay);
  padding: 4px;
  font-size: 12.5px;
  color: var(--kf-ink);
  user-select: none;
}
.kf-ctx-item {
  position: relative;
  padding: 6px 10px;
  border-radius: 6px;
  cursor: pointer;
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 16px;
  line-height: 1.4;
  color: var(--kf-ink);
  white-space: nowrap;
  transition: background-color 0.12s ease, color 0.12s ease;
}
.kf-ctx-item:hover {
  background: var(--kf-primary-soft);
  color: var(--kf-primary);
}
.kf-ctx-item:focus-visible {
  outline: 1.5px solid var(--kf-primary-border);
  outline-offset: -2px;
  background: var(--kf-primary-soft);
  color: var(--kf-primary);
}
.kf-ctx-item.danger {
  color: var(--kf-danger-ink);
}
.kf-ctx-item.danger:hover {
  background: var(--kf-danger-bg);
  color: var(--kf-danger-ink);
}
.kf-ctx-item.disabled {
  opacity: 0.42;
  cursor: not-allowed;
  pointer-events: none;
}
.kf-ctx-label {
  flex: 1;
  min-width: 0;
  overflow: hidden;
  text-overflow: ellipsis;
}
.kf-ctx-shortcut {
  font-size: 10.5px;
  color: var(--kf-muted);
  margin-left: 16px;
}
.kf-ctx-sep {
  height: 1px;
  background: var(--kf-border);
  margin: 4px 6px;
}
.kf-ctx-arrow {
  color: var(--kf-muted);
  font-size: 10px;
}
.kf-ctx-sub {
  display: none;
  position: absolute;
  left: 100%;
  top: -4px;
  min-width: 160px;
  background: var(--kf-elevated);
  border: 1px solid var(--kf-border-strong);
  border-radius: var(--kf-radius-sm);
  box-shadow: var(--kf-shadow-overlay);
  padding: 4px;
  color: var(--kf-ink);
}
.kf-ctx-item.sub:hover .kf-ctx-sub {
  display: block;
}
</style>
