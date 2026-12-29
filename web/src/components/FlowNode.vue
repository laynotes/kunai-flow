<script setup lang="ts">
import { computed } from 'vue'
import { Handle, Position } from '@vue-flow/core'
import { NODE_KINDS } from '@/flowTypes'

const PLAN_KINDS: Record<string, { label: string; color: string }> = {
  plan_start: { label: '开始', color: '#475569' },
  plan_job: { label: '任务分支', color: '#2563eb' },
  plan_end: { label: '结束', color: '#475569' }
}
function meta(kind: string) {
  return NODE_KINDS[kind] || PLAN_KINDS[kind] || { label: kind, color: '#475569' }
}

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
    :style="{ '--vf-accent': meta(data.kind).color }"
  >
    <Handle v-if="data.kind !== 'plan_start'" type="target" :position="Position.Left" class="vf-handle" />
    <div class="vf-top" :class="{ disabled: isDisabled }">
      <span class="vf-kind">
        {{ data.stageLabel ? `${data.stageLabel} · ` : '' }}{{ meta(data.kind).label }}
      </span>
      <span v-if="data.kind === 'plan_job'" class="vf-expand-tip">点击展开</span>
      <span v-else class="vf-status" :class="data.status">
        <template v-if="isDisabled">已禁用</template>
        <template v-else-if="data.status === 'succeeded'">成功</template>
        <template v-else-if="data.status === 'failed'">失败</template>
        <template v-else-if="data.status === 'running'">运行中</template>
        <template v-else-if="data.status === 'warning'">警告</template>
        <template v-else-if="data.status === 'skipped'">跳过</template>
        <template v-else-if="data.status === 'waiting_approval'">待审批</template>
      </span>
    </div>
    <div class="vf-body">
      <div class="vf-name" :class="{ 'line-through': isDisabled }">{{ data.name }}</div>
      <div class="vf-summary" :title="data.summary">{{ data.summary || '（未配置命令）' }}</div>
      <div class="vf-badges">
        <span v-if="isDisabled" class="b dis">已禁用 · 跳过</span>
        <span v-else-if="data.if_expr" class="b if" :title="data.if_expr">if</span>
        <span v-if="data.needsText" class="b if" :title="data.needsText">needs: {{ data.needsText }}</span>
        <span v-if="data.timeout_secs" class="b">{{ data.timeout_secs >= 60 ? (data.timeout_secs / 60) + 'm' : data.timeout_secs + 's' }}</span>
        <span v-if="data.retries" class="b">重试{{ data.retries }}</span>
        <span v-if="data.continue_on_error" class="b">容错</span>
      </div>
    </div>
    <Handle v-if="data.kind !== 'plan_end'" type="source" :position="Position.Right" class="vf-handle" />
  </div>
</template>

<style>
.vf-node {
  width: 228px;
  border: 1px solid var(--kf-border-strong);
  border-radius: var(--kf-radius);
  background: var(--kf-surface);
  overflow: visible;
  box-shadow: var(--kf-shadow);
  font-family: Inter, -apple-system, 'PingFang SC', sans-serif;
  transition: border-color .15s, box-shadow .15s, opacity .15s;
}
.vf-node.is-plan-job { border-style: dashed; border-color: var(--kf-primary-border); cursor: pointer; }
.vf-node.is-plan-job:hover { border-color: var(--kf-primary); box-shadow: 0 4px 12px var(--kf-primary-soft); }
.vf-node.is-disabled { opacity: .66; border-style: dashed; border-color: var(--kf-border-strong); }
.vf-node.selected { opacity: 1; border-color: var(--kf-primary); border-style: solid; box-shadow: 0 0 0 3px var(--kf-primary-soft); }
.vf-node.running { border-color: var(--kf-primary); box-shadow: 0 0 0 3px var(--kf-primary-soft); }
.vf-node.failed { border-color: var(--kf-danger-ink); }
.vf-top {
  display: flex;
  justify-content: space-between;
  align-items: center;
  padding: 5px 10px;
  font-size: 11px;
  font-weight: 600;
  border-radius: calc(var(--kf-radius) - 1px) calc(var(--kf-radius) - 1px) 0 0;
  background: color-mix(in srgb, var(--vf-accent) 11%, var(--kf-surface));
  color: var(--vf-accent);
  border-bottom: 1px solid color-mix(in srgb, var(--vf-accent) 18%, var(--kf-border));
}
.vf-top.disabled {
  background: var(--kf-surface-soft);
  color: var(--kf-muted);
  border-bottom-color: var(--kf-border);
}
.vf-expand-tip { font-size: 10.5px; color: var(--kf-primary); font-weight: 600; }
.vf-status { font-size: 10.5px; color: var(--kf-muted); font-weight: 600; }
.vf-status.succeeded { color: var(--kf-success-ink); }
.vf-status.running { color: var(--kf-primary); }
.vf-status.failed { color: var(--kf-danger-ink); }
.vf-status.warning, .vf-status.waiting_approval { color: var(--kf-warn-ink); }
.vf-body { padding: 8px 10px 9px; }
.vf-name { font-size: 13px; font-weight: 600; color: var(--kf-ink); margin-bottom: 3px; white-space: nowrap; overflow: hidden; text-overflow: ellipsis; }
.vf-name.line-through { text-decoration: line-through; color: var(--kf-muted); }
.vf-summary { font-family: 'JetBrains Mono', Menlo, monospace; font-size: 11px; color: var(--kf-muted); height: 28px; overflow: hidden; line-height: 1.35; word-break: break-all; }
.vf-badges { display: flex; gap: 4px; margin-top: 5px; flex-wrap: wrap; }
.vf-badges:empty { display: none; }
.vf-badges .b { font-size: 10.5px; background: var(--kf-surface-soft); color: var(--kf-ink-2); padding: 1px 6px; border-radius: 4px; border: 1px solid var(--kf-border); }
.vf-badges .b.if { background: var(--kf-purple-bg); color: var(--kf-purple-ink); border-color: var(--kf-purple-border); }
.vf-badges .b.dis { background: var(--kf-warn-bg); color: var(--kf-warn-ink); border-color: var(--kf-warn-border); font-weight: 600; }
.vf-handle { width: 11px !important; height: 11px !important; background: var(--kf-primary) !important; border: 2px solid var(--kf-surface) !important; box-shadow: 0 0 0 2px var(--kf-primary-soft); transition: transform .12s, box-shadow .12s; }
.vf-handle:hover { transform: scale(1.25); box-shadow: 0 0 0 4px var(--kf-primary-soft); }
</style>
