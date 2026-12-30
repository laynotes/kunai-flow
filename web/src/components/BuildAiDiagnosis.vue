<script setup lang="ts">
import { ref, watch } from 'vue'
import { useRouter } from 'vue-router'
import { useMessage } from 'naive-ui'
import { Activity, Copy, RefreshCw, Sparkles, Wrench } from 'lucide-vue-next'
import { api, errMsg } from '@/api'
import { toLocal } from '@/time'

interface BuildDiagnosis {
  build_id: string
  trace_id: string
  model: string
  category: string
  summary: string
  root_cause: string
  suggestions: string[]
  raw_markdown: string
  created_by: string
  created_at: string
}

const props = defineProps<{
  buildId: string
  status: string
}>()

const router = useRouter()
const message = useMessage()

const loading = ref(false)
const diagnosing = ref(false)
const diagnosis = ref<BuildDiagnosis | null>(null)
const errorText = ref('')

async function loadCached() {
  if (!props.buildId) {
    diagnosis.value = null
    return
  }
  loading.value = true
  errorText.value = ''
  try {
    const res = await api.get(`/builds/${props.buildId}/ai-diagnose`)
    diagnosis.value = res?.diagnosis || null
  } catch {
    diagnosis.value = null
  } finally {
    loading.value = false
  }
}

async function runDiagnosis(force = false) {
  if (!props.buildId) return
  diagnosing.value = true
  errorText.value = ''
  try {
    const res = await api.post(`/builds/${props.buildId}/ai-diagnose`, { force })
    diagnosis.value = res?.diagnosis || null
    message.success('已完成 AI 根因诊断')
  } catch (e) {
    errorText.value = errMsg(e)
    message.error(errorText.value)
  } finally {
    diagnosing.value = false
  }
}

function openTrace(traceId: string) {
  if (!traceId) return
  router.push({ path: '/ai-settings', query: { tab: 'traces', kind: 'ai', trace: traceId } })
}

async function copySuggestions() {
  if (!diagnosis.value) return
  const d = diagnosis.value
  const text = [
    `[AI 根因诊断] ${d.category ? `[${d.category}] ` : ''}${d.summary}`,
    `根因分析：${d.root_cause}`,
    ...(d.suggestions?.length ? ['修复建议：', ...d.suggestions.map((s, i) => `${i + 1}. ${s}`)] : []),
  ].join('\n')
  try {
    await navigator.clipboard.writeText(text)
    message.success('已复制诊断结论')
  } catch {
    message.error('复制失败')
  }
}

watch(() => props.buildId, loadCached, { immediate: true })

defineExpose({ runDiagnosis, diagnosis })
</script>

<template>
  <div v-if="diagnosis || status === 'failed'" class="diag-wrap">
    <!-- 已有诊断结果 -->
    <div v-if="diagnosis" class="diag-card">
      <div class="diag-hd">
        <div class="diag-hd-left">
          <Sparkles :size="14" class="diag-ico" />
          <b>AI 根因诊断</b>
          <n-tag v-if="diagnosis.category" size="tiny" :bordered="false" type="error">{{ diagnosis.category }}</n-tag>
        </div>
        <div class="diag-hd-right">
          <button
            v-if="diagnosis.trace_id"
            type="button"
            class="diag-trace-pill kf-mono"
            title="在「AI 与 MCP 中心 · 调用追踪」查看完整链路"
            @click="openTrace(diagnosis.trace_id)"
          >
            <Activity :size="10.5" />
            {{ diagnosis.trace_id }}
          </button>
          <n-button size="tiny" quaternary @click="copySuggestions">
            <template #icon><Copy :size="12" /></template>
            复制
          </n-button>
          <n-button size="tiny" secondary :loading="diagnosing" @click="runDiagnosis(true)">
            <template #icon><RefreshCw :size="12" /></template>
            重新诊断
          </n-button>
        </div>
      </div>

      <div class="diag-summary">{{ diagnosis.summary }}</div>
      <div v-if="diagnosis.root_cause" class="diag-cause">{{ diagnosis.root_cause }}</div>

      <div v-if="diagnosis.suggestions?.length" class="diag-sug-wrap">
        <div class="diag-sug-title"><Wrench :size="12" /> 修复建议</div>
        <ol class="diag-sug-list">
          <li v-for="(s, idx) in diagnosis.suggestions" :key="idx">{{ s }}</li>
        </ol>
      </div>

      <div class="diag-foot kf-muted">
        <span v-if="diagnosis.model" class="kf-mono">{{ diagnosis.model }}</span>
        <span v-if="diagnosis.created_at">· {{ toLocal(diagnosis.created_at) }}</span>
        <span v-if="diagnosis.created_by">· {{ diagnosis.created_by }}</span>
      </div>
    </div>

    <!-- 尚未诊断：一键触发条 -->
    <div v-else-if="status === 'failed'" class="diag-cta">
      <div class="diag-cta-left">
        <Sparkles :size="15" class="diag-ico" />
        <div>
          <div class="diag-cta-title">构建执行失败，可一键进行 AI 根因诊断</div>
          <div class="diag-cta-sub">自动抽取失败步骤尾部日志、命令与触发参数，生成根因定位与修复建议（调用过程记录至 AI 链路追踪）。</div>
        </div>
      </div>
      <n-button size="small" type="primary" :loading="diagnosing || loading" @click="runDiagnosis(false)">
        <template #icon><Sparkles :size="13" /></template>
        一键 AI 诊断
      </n-button>
    </div>

    <div v-if="errorText" class="diag-err">{{ errorText }}</div>
  </div>
</template>

<style scoped>
.diag-wrap { margin-bottom: 14px; display: flex; flex-direction: column; gap: 6px; }
.diag-card {
  border: 1px solid var(--kf-primary-border);
  border-radius: var(--kf-radius-sm);
  background: var(--kf-surface-soft);
  padding: 12px 14px;
  display: flex;
  flex-direction: column;
  gap: 8px;
}
.diag-hd { display: flex; align-items: center; justify-content: space-between; gap: 8px; flex-wrap: wrap; }
.diag-hd-left, .diag-hd-right { display: flex; align-items: center; gap: 6px; flex-wrap: wrap; }
.diag-ico { color: var(--kf-primary); flex-shrink: 0; }
.diag-trace-pill {
  display: inline-flex;
  align-items: center;
  gap: 3px;
  border: 1px solid var(--kf-border);
  background: var(--kf-ai-badge-bg);
  color: var(--kf-ai-badge-ink);
  border-radius: 99px;
  padding: 1px 7px;
  font-size: 10.5px;
  cursor: pointer;
}
.diag-trace-pill:hover { border-color: var(--kf-primary-border); }
.diag-summary { font-size: 13px; font-weight: 650; color: var(--kf-ink); line-height: 1.45; }
.diag-cause {
  font-size: 12px;
  color: var(--kf-ink-2);
  line-height: 1.6;
  padding: 8px 10px;
  border-radius: 6px;
  background: var(--kf-surface);
  border: 1px solid var(--kf-border);
  white-space: pre-wrap;
  word-break: break-word;
}
.diag-sug-wrap { display: flex; flex-direction: column; gap: 4px; }
.diag-sug-title { display: inline-flex; align-items: center; gap: 5px; font-size: 12px; font-weight: 600; color: var(--kf-ink); }
.diag-sug-list { margin: 0; padding-left: 18px; display: flex; flex-direction: column; gap: 4px; font-size: 12px; color: var(--kf-ink-2); line-height: 1.5; }
.diag-foot { font-size: 11px; display: flex; gap: 6px; flex-wrap: wrap; }

.diag-cta {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 12px;
  flex-wrap: wrap;
  padding: 11px 14px;
  border-radius: var(--kf-radius-sm);
  border: 1px solid var(--kf-primary-border);
  background: var(--kf-primary-soft);
}
.diag-cta-left { display: flex; align-items: center; gap: 10px; flex: 1; min-width: 240px; }
.diag-cta-title { font-size: 13px; font-weight: 650; color: var(--kf-ink); }
.diag-cta-sub { font-size: 11.5px; color: var(--kf-muted); margin-top: 2px; line-height: 1.45; }
.diag-err { font-size: 12px; color: var(--kf-danger-ink); background: var(--kf-danger-bg); border: 1px solid var(--kf-danger-border); padding: 7px 10px; border-radius: 6px; }
</style>
