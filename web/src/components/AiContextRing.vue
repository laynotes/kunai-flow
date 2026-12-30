<script setup lang="ts">
import { computed, ref } from 'vue'
import type { AiChatMessage } from '@/ai'

const props = defineProps<{
  messages: AiChatMessage[]
  draftInput: string
  includeContext: boolean
  liveYamlLength: number
  activeModel: string
  contextWindow: number
}>()

const emit = defineEmits<{
  (e: 'update:include-context', val: boolean): void
  (e: 'new-chat'): void
}>()

const open = ref(false)

function estimateTokens(text: string): number {
  if (!text) return 0
  let cjk = 0
  for (let i = 0; i < text.length; i++) {
    if (text.charCodeAt(i) > 0x7f) cjk++
  }
  const ascii = text.length - cjk
  return Math.ceil(cjk / 1.2 + ascii / 3.8)
}

const systemTokens = 1200

const chatTokens = computed(() => {
  const recent = props.messages.slice(-20)
  return recent.reduce((acc, m) => acc + estimateTokens(m.content || '') + 8, 0)
})

const yamlTokens = computed(() => {
  if (!props.includeContext || props.liveYamlLength <= 0) return 0
  return Math.ceil(Math.min(props.liveYamlLength, 24000) / 3.4)
})

const draftTokens = computed(() => estimateTokens(props.draftInput || ''))

const totalTokens = computed(() => systemTokens + chatTokens.value + yamlTokens.value + draftTokens.value)
const windowTokens = computed(() => Math.max(props.contextWindow || 128000, 4096))
const ratio = computed(() => totalTokens.value / windowTokens.value)
const clampedRatio = computed(() => Math.min(1, Math.max(0, ratio.value)))

const percentText = computed(() => {
  const pct = ratio.value * 100
  if (pct > 0 && pct < 0.1) return '<0.1%'
  return `${pct.toFixed(1)}%`
})

const levelClass = computed(() => {
  if (ratio.value >= 0.85) return 'danger'
  if (ratio.value >= 0.65) return 'warn'
  return 'normal'
})

const strokeColor = computed(() => {
  if (levelClass.value === 'danger') return 'var(--kf-danger-ink)'
  if (levelClass.value === 'warn') return 'var(--kf-warn-ink)'
  return 'var(--kf-primary)'
})

function formatWindow(n: number): string {
  if (n % 1000000 === 0) return `${n / 1000000}M`
  if (n % 1000 === 0) return `${n / 1000}k`
  return n.toLocaleString()
}

const r = 6.8
const circ = 2 * Math.PI * r
const dashOffset = computed(() => circ * (1 - clampedRatio.value))
const tooltip = computed(
  () => `预计上下文 ${totalTokens.value.toLocaleString()} / ${formatWindow(windowTokens.value)} (${percentText.value})`
)
</script>

<template>
  <n-popover
    v-model:show="open"
    trigger="click"
    placement="top-end"
    :show-arrow="false"
    raw
    style="padding:0"
  >
    <template #trigger>
      <button type="button" class="ctx-ring-btn" :title="tooltip" :aria-label="tooltip">
        <svg width="18" height="18" viewBox="0 0 18 18" class="ctx-ring-svg">
          <circle
            cx="9"
            cy="9"
            :r="r"
            fill="none"
            stroke="var(--kf-border-strong)"
            stroke-width="2.2"
          />
          <circle
            v-if="clampedRatio > 0"
            cx="9"
            cy="9"
            :r="r"
            fill="none"
            :stroke="strokeColor"
            stroke-width="2.2"
            stroke-linecap="round"
            :stroke-dasharray="circ"
            :stroke-dashoffset="dashOffset"
            transform="rotate(-90 9 9)"
          />
        </svg>
      </button>
    </template>

    <div class="ctx-card">
      <div class="ctx-hd">
        <span class="ctx-title">预计上下文</span>
        <span class="ctx-stat" :class="levelClass">
          {{ totalTokens.toLocaleString() }} / {{ formatWindow(windowTokens) }} ({{ percentText }})
        </span>
      </div>

      <div class="ctx-bar-track">
        <div
          class="ctx-bar-fill"
          :class="levelClass"
          :style="{ width: Math.min(100, clampedRatio * 100) + '%' }"
        ></div>
      </div>

      <div class="ctx-sub-row">
        <span class="ctx-model kf-mono">{{ activeModel || '默认模型' }}</span>
        <span class="ctx-src">估算窗口</span>
      </div>

      <div class="ctx-breakdown">
        <div class="ctx-row">
          <span>系统提示与环境资源</span>
          <span class="kf-mono">{{ systemTokens.toLocaleString() }}</span>
        </div>
        <div class="ctx-row">
          <span>历史对话（最近 20 条）</span>
          <span class="kf-mono">{{ chatTokens.toLocaleString() }}</span>
        </div>
        <div class="ctx-row">
          <span>当前画布 YAML</span>
          <span class="kf-mono">{{ yamlTokens.toLocaleString() }}</span>
        </div>
        <div class="ctx-row">
          <span>输入草稿</span>
          <span class="kf-mono">{{ draftTokens.toLocaleString() }}</span>
        </div>
      </div>

      <div class="ctx-divider"></div>

      <div class="ctx-switch-row">
        <span>附带当前画布 YAML 上下文</span>
        <n-switch
          :value="includeContext"
          size="small"
          @update:value="(v: boolean) => emit('update:include-context', v)"
        />
      </div>

      <button
        v-if="messages.length"
        type="button"
        class="ctx-clear-btn"
        @click="open = false; emit('new-chat')"
      >
        新建对话清空上下文
      </button>
    </div>
  </n-popover>
</template>

<style scoped>
.ctx-ring-btn {
  width: 28px;
  height: 28px;
  border: none;
  border-radius: 6px;
  background: transparent;
  display: inline-flex;
  align-items: center;
  justify-content: center;
  cursor: pointer;
  flex-shrink: 0;
  transition: background-color 0.14s;
}
.ctx-ring-btn:hover { background: var(--kf-surface-hover); }
.ctx-ring-svg { display: block; }

.ctx-card {
  width: 296px;
  padding: 12px 14px;
  border-radius: 11px;
  background: var(--kf-elevated);
  border: 1px solid var(--kf-border-strong);
  box-shadow: var(--kf-shadow-overlay);
  display: flex;
  flex-direction: column;
  gap: 8px;
  color: var(--kf-ink);
}
.ctx-hd { display: flex; align-items: center; justify-content: space-between; gap: 6px; flex-wrap: wrap; }
.ctx-title { font-size: 13px; font-weight: 700; }
.ctx-stat { font-size: 11.5px; font-weight: 600; }
.ctx-stat.normal { color: var(--kf-ink); }
.ctx-stat.warn { color: var(--kf-warn-ink); }
.ctx-stat.danger { color: var(--kf-danger-ink); }

.ctx-bar-track { height: 6px; border-radius: 99px; background: var(--kf-surface-soft); overflow: hidden; }
.ctx-bar-fill { height: 100%; border-radius: 99px; background: var(--kf-primary); transition: width 0.2s; }
.ctx-bar-fill.warn { background: var(--kf-warn-ink); }
.ctx-bar-fill.danger { background: var(--kf-danger-ink); }

.ctx-sub-row { display: flex; align-items: center; justify-content: space-between; gap: 8px; font-size: 11px; color: var(--kf-muted); }
.ctx-model { overflow: hidden; text-overflow: ellipsis; white-space: nowrap; min-width: 0; }
.ctx-src { flex-shrink: 0; }

.ctx-breakdown { display: flex; flex-direction: column; gap: 4px; margin-top: 2px; }
.ctx-row { display: flex; align-items: center; justify-content: space-between; font-size: 11.5px; color: var(--kf-muted); }
.ctx-row .kf-mono { color: var(--kf-ink-2); }

.ctx-divider { height: 1px; background: var(--kf-border); margin: 2px 0; }
.ctx-switch-row { display: flex; align-items: center; justify-content: space-between; gap: 8px; font-size: 12px; color: var(--kf-ink-2); }

.ctx-clear-btn {
  margin-top: 2px;
  height: 28px;
  border: 1px solid var(--kf-border);
  border-radius: 6px;
  background: var(--kf-surface-soft);
  color: var(--kf-ink-2);
  font-size: 12px;
  cursor: pointer;
}
.ctx-clear-btn:hover { background: var(--kf-surface-hover); color: var(--kf-ink); }
</style>
