<script setup lang="ts">
import { computed } from 'vue'
import { Handle, Position } from '@vue-flow/core'
import { NODE_KINDS } from '@/flowTypes'

const PLAN_KINDS: Record<string, { label: string; color: string; bg: string }> = {
  plan_start: { label: '开始', color: '#334155', bg: '#f1f5f9' },
  plan_job: { label: '任务分支', color: '#2563eb', bg: '#eff6ff' },
  plan_end: { label: '结束', color: '#334155', bg: '#f1f5f9' }
}
function meta(kind: string) { return NODE_KINDS[kind] || PLAN_KINDS[kind] || { label: kind, color: '#334155', bg: '#f1f5f9' } }

const props = defineProps<{
  id: string
  selected?: boolean
  data: {
    name: string; kind: string; summary: string; if_expr?: string
    timeout_secs?: number | null; retries?: number; continue_on_error?: boolean
    status?: string; duration_ms?: number
    stageLabel?: string; needsText?: string
  }
}>()

const isDisabled = computed(() => (props.data.if_expr || '').trim().toLowerCase() === 'false')
</script>

<template>
  <div
    class="vf-node"
    :class="{
      selected,
      running: data.status === 'running',
      failed: data.status === 'failed',
      'is-disabled': isDisabled,
      'is-plan-job': data.kind === 'plan_job',
      'is-terminal': data.kind === 'plan_start' || data.kind === 'plan_end'
    }"
  >
    <Handle v-if="data.kind !== 'plan_start'" type="target" :position="Position.Left" class="vf-handle" />
    <div class="vf-top" :style="{ background: isDisabled ? '#f1f5f9' : meta(data.kind).bg }">
      <span class="vf-kind" :style="{ color: isDisabled ? '#64748b' : meta(data.kind).color }">
        {{ data.stageLabel ? `${data.stageLabel} · ` : '' }}{{ meta(data.kind).label }}
      </span>
      <span v-if="data.kind === 'plan_job'" class="vf-expand-tip">点击展开 ▸</span>
      <span v-else class="vf-status">
        <template v-if="isDisabled">⊘</template>
        <template v-else-if="data.status === 'succeeded'">✔</template>
        <template v-else-if="data.status === 'failed'">✖</template>
        <template v-else-if="data.status === 'running'">●</template>
        <template v-else-if="data.status === 'warning'">⚠</template>
        <template v-else-if="data.status === 'skipped'">↷</template>
        <template v-else-if="data.status === 'waiting_approval'">⏸</template>
      </span>
    </div>
    <div class="vf-body">
      <div class="vf-name" :class="{ 'line-through': isDisabled }">{{ data.name }}</div>
      <div class="vf-summary" :title="data.summary">{{ data.summary || '（未配置命令）' }}</div>
      <div class="vf-badges">
        <span v-if="isDisabled" class="b dis">已禁用 · 跳过</span>
        <span v-else-if="data.if_expr" class="b if" :title="data.if_expr">if</span>
        <span v-if="data.needsText" class="b if" :title="data.needsText">needs: {{ data.needsText }}</span>
        <span v-if="data.timeout_secs" class="b">⏱{{ data.timeout_secs >= 60 ? (data.timeout_secs / 60) + 'm' : data.timeout_secs + 's' }}</span>
        <span v-if="data.retries" class="b">重试{{ data.retries }}</span>
        <span v-if="data.continue_on_error" class="b">容错</span>
      </div>
    </div>
    <Handle v-if="data.kind !== 'plan_end'" type="source" :position="Position.Right" class="vf-handle" />
  </div>
</template>

<style>
.vf-node { width: 228px; border: 1.5px solid #cbd5e1; border-radius: 10px; background: var(--kf-surface, #fff); overflow: visible; box-shadow: 0 2px 8px rgba(15,23,42,.06); font-family: -apple-system, 'PingFang SC', sans-serif; transition: border-color .15s, box-shadow .15s, opacity .15s; }
html.kf-dark .vf-node { border-color: #334155; box-shadow: 0 2px 10px rgba(0,0,0,.35); }
.vf-node.is-plan-job { border-style: dashed; border-color: #93c5fd; cursor: pointer; }
.vf-node.is-plan-job:hover { border-color: #2563eb; box-shadow: 0 4px 12px rgba(37,99,235,.14); }
.vf-node.is-disabled { opacity: .66; border-style: dashed; border-color: #94a3b8; }
.vf-node.selected { opacity: 1; border-color: #2563eb; border-style: solid; box-shadow: 0 0 0 3px rgba(37,99,235,.18); }
.vf-node.running { border-color: #3b82f6; box-shadow: 0 0 0 3px rgba(59,130,246,.25); }
.vf-node.failed { border-color: #ef4444; }
.vf-top { display: flex; justify-content: space-between; align-items: center; padding: 5px 10px; font-size: 11px; font-weight: 600; border-radius: 8px 8px 0 0; }
.vf-expand-tip { font-size: 10px; color: #2563eb; font-weight: 600; }
.vf-status { color: #16a34a; font-weight: 700; }
.vf-node.running .vf-status { color: #3b82f6; }
.vf-node.failed .vf-status { color: #ef4444; }
.vf-body { padding: 8px 10px 9px; }
.vf-name { font-size: 13px; font-weight: 650; color: var(--kf-ink, #0f172a); margin-bottom: 3px; white-space: nowrap; overflow: hidden; text-overflow: ellipsis; }
.vf-name.line-through { text-decoration: line-through; color: #64748b; }
.vf-summary { font-family: 'JetBrains Mono', Menlo, monospace; font-size: 10.5px; color: var(--kf-muted, #64748b); height: 28px; overflow: hidden; line-height: 1.35; word-break: break-all; }
.vf-badges { display: flex; gap: 4px; margin-top: 5px; flex-wrap: wrap; }
.vf-badges:empty { display: none; }
.vf-badges .b { font-size: 10px; background: #f1f5f9; color: #475569; padding: 1px 5px; border-radius: 4px; }
html.kf-dark .vf-badges .b { background: #1e293b; color: #cbd5e1; }
.vf-badges .b.if { background: #ede9fe; color: #6d28d9; }
.vf-badges .b.dis { background: #fef3c7; color: #92400e; font-weight: 600; }
.vf-handle { width: 12px !important; height: 12px !important; background: #2563eb !important; border: 2px solid #fff !important; box-shadow: 0 0 0 3px rgba(37,99,235,.08); transition: transform .12s, box-shadow .12s; }
.vf-handle:hover { transform: scale(1.3); box-shadow: 0 0 0 5px rgba(37,99,235,.22); }
</style>
