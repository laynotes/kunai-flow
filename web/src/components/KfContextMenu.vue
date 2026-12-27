<script setup lang="ts">
export interface CtxItem {
  key?: string
  label?: string
  divider?: boolean
  danger?: boolean
  children?: CtxItem[]
}
defineProps<{ show: boolean; x: number; y: number; items: CtxItem[] }>()
const emit = defineEmits<{ (e: 'select', key: string): void }>()
</script>

<template>
  <div v-if="show" class="kf-ctx" role="menu" :style="{ left: x + 'px', top: y + 'px' }" @click.stop @contextmenu.prevent>
    <template v-for="(it, i) in items" :key="i">
      <div v-if="it.divider" class="kf-ctx-sep" />
      <div v-else class="kf-ctx-item" :class="{ danger: it.danger, sub: !!it.children?.length }" role="menuitem" tabindex="0"
        @click="!it.children?.length && emit('select', it.key || '')"
        @keydown.enter.prevent="!it.children?.length && emit('select', it.key || '')">
        <span>{{ it.label }}</span>
        <span v-if="it.children?.length" class="kf-ctx-arrow">▸</span>
        <div v-if="it.children?.length" class="kf-ctx-sub">
          <div v-for="(c, j) in it.children" :key="j" class="kf-ctx-item" role="menuitem" tabindex="0" @click.stop="emit('select', c.key || '')" @keydown.enter.prevent="emit('select', c.key || '')">{{ c.label }}</div>
        </div>
      </div>
    </template>
  </div>
</template>

<style scoped>
.kf-ctx { position: fixed; z-index: 3000; min-width: 170px; background: #fff; border: 1px solid #e2e8f0; border-radius: 8px; box-shadow: 0 8px 24px rgba(15, 23, 42, .16); padding: 5px; font-size: 12px; }
.kf-ctx-item { position: relative; padding: 7px 10px; border-radius: 5px; cursor: pointer; display: flex; align-items: center; justify-content: space-between; gap: 12px; color: #1e293b; white-space: nowrap; }
.kf-ctx-item:hover { background: #eff6ff; color: #1d4ed8; }
.kf-ctx-item:focus-visible { outline: 2px solid #93c5fd; outline-offset: -2px; background: #eff6ff; color: #1d4ed8; }
.kf-ctx-item.danger { color: #dc2626; }
.kf-ctx-item.danger:hover { background: #fef2f2; }
.kf-ctx-sep { height: 1px; background: #e2e8f0; margin: 4px 2px; }
.kf-ctx-arrow { color: #94a3b8; font-size: 10px; }
.kf-ctx-sub { display: none; position: absolute; left: 100%; top: -5px; min-width: 160px; background: #fff; border: 1px solid #e2e8f0; border-radius: 8px; box-shadow: 0 8px 24px rgba(15, 23, 42, .16); padding: 5px; }
.kf-ctx-item.sub:hover .kf-ctx-sub { display: block; }
</style>
