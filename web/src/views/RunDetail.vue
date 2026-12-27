<script setup lang="ts">
import { computed, onMounted, onUnmounted, ref, watch } from 'vue'
import { useRoute, useRouter } from 'vue-router'
import { api } from '@/api'
import { toLocal } from '@/time'

const route = useRoute()
const router = useRouter()
const run = ref<any>(null)
const loading = ref(false)
const selectedJobId = ref('')
const jobDetail = ref<any>(null)
const jobLogs = ref<any[]>([])
let timer: number | undefined
let busy = false

const statusText: Record<string, string> = { queued: '排队中', running: '运行中', succeeded: '成功', failed: '失败', canceled: '已取消', waiting_approval: '待审批', warning: '失败已忽略', skipped: '已跳过', pending: '等待中' }
const statusType: Record<string, any> = { queued: 'info', running: 'primary', succeeded: 'success', failed: 'error', canceled: 'warning', waiting_approval: 'warning', warning: 'warning', skipped: 'info', pending: 'info' }

const runId = computed(() => String(route.params.id || ''))
const selectedJob = computed(() => (run.value?.jobs || []).find((j: any) => j.id === selectedJobId.value))
const jobLayers = computed(() => {
  const jobs: any[] = run.value?.jobs || []
  if (!jobs.length) return []
  const byKey = new Map<string, any>(jobs.map((j: any) => [j.job_key, j]))
  const memo = new Map<string, number>()
  const layerOf = (j: any, guard: string[]): number => {
    if (memo.has(j.job_key)) return memo.get(j.job_key)!
    if (guard.includes(j.job_key)) return 0
    const needs: string[] = j.needs || []
    const vals = needs.map(k => byKey.get(k)).filter(Boolean).map(u => layerOf(u, [...guard, j.job_key]))
    const l = vals.length ? 1 + Math.max(...vals) : 0
    memo.set(j.job_key, l)
    return l
  }
  const groups = new Map<number, any[]>()
  for (const j of jobs) { const l = layerOf(j, []); if (!groups.has(l)) groups.set(l, []); groups.get(l)!.push(j) }
  return [...groups.keys()].sort((a, b) => a - b).map(k => groups.get(k)!)
})

function jobDuration(j: any) {
  if (!j.started_at || !j.finished_at) return j.status === 'running' ? '进行中…' : '—'
  const ms = new Date(j.finished_at.replace(' ', 'T') + 'Z').getTime() - new Date(j.started_at.replace(' ', 'T') + 'Z').getTime()
  return isNaN(ms) ? '—' : `${Math.max(0.1, ms / 1000).toFixed(1)}s`
}
function jobSteps(j: any) {
  return (j.steps_state || []).filter((s: any) => s.status === 'succeeded' || s.status === 'warning' || s.status === 'failed').length
}
const jobStepRows = computed(() => {
  const detail = jobDetail.value
  if (!detail) return []
  const done: any[] = detail.steps_state || []
  const meta: any[] = detail.steps_meta || []
  const byIndex = new Map<number, any>()
  done.forEach((s, i) => byIndex.set(s.index ?? i, s))
  const rows = meta.map((m, i) => {
    const d = byIndex.get(i)
    return d ? { ...d, meta: m } : { name: m.name, kind: m.kind, index: i, status: detail.status === 'canceled' ? 'canceled' : 'pending', duration_ms: 0, meta: m }
  })
  return rows.length ? rows : done
})
const logText = computed(() => jobLogs.value.slice(-500).map((l: any) => l.line).join('\n') || '（暂无日志）')

async function loadRun() {
  if (!runId.value) return
  try {
    const r = await api.get(`/runs/${runId.value}`)
    run.value = r
    if (!selectedJobId.value && r.jobs?.length) {
      const pick = r.jobs.find((j: any) => j.status === 'running' || j.status === 'failed') || r.jobs[0]
      selectedJobId.value = pick.id
    }
  } catch { /* 保留上一帧 */ }
}
async function loadJob() {
  if (!selectedJobId.value) return
  try {
    const r = await api.get(`/builds/${selectedJobId.value}`)
    jobDetail.value = r.build; jobLogs.value = r.logs || []
  } catch { /* ignore */ }
}
async function selectJob(j: any) {
  selectedJobId.value = j.id
  jobDetail.value = null; jobLogs.value = []
  await loadJob()
}
async function refresh() {
  if (busy) return
  busy = true
  try { await loadRun(); await loadJob() } finally { busy = false }
}
watch(runId, (v, old) => {
  if (!v || v === old) return
  selectedJobId.value = ''
  jobDetail.value = null; jobLogs.value = []
  refresh()
})

onMounted(async () => {
  const qj = String(route.query.job || '')
  if (qj) selectedJobId.value = qj
  loading.value = true
  await refresh()
  loading.value = false
  timer = window.setInterval(refresh, 2000)
})
onUnmounted(() => { if (timer) clearInterval(timer) })
</script>

<template>
  <div class="kf-page">
    <div class="kf-head">
      <div>
        <div class="kf-flex" style="gap:10px">
          <n-button size="small" @click="router.push('/pipelines')">← 返回任务区</n-button>
          <h1 class="kf-title" style="margin:0">运行链路
            <n-tag v-if="run" size="small" :bordered="false" :type="statusType[run.status] || 'info'" style="vertical-align:middle">{{ statusText[run.status] || run.status }}</n-tag>
          </h1>
        </div>
        <div class="kf-sub" v-if="run">
          {{ run.pipeline_name }} · {{ run.branch || '-' }} · 触发人 {{ run.trigger_by }} · {{ toLocal(run.created_at) }}
          <span class="kf-mono" style="margin-left:6px">#{{ run.id.slice(0, 8) }}</span>
        </div>
      </div>
      <div class="kf-flex">
        <n-button size="small" @click="refresh">刷新</n-button>
      </div>
    </div>

    <div v-if="run">
      <n-card size="small" title="总体链路" style="margin-bottom:14px">
        <div class="chain">
          <div class="chain-node">开始</div>
          <div class="chain-arrow">→</div>
          <div class="chain-stages">
            <template v-for="(layer, li) in jobLayers" :key="li">
              <div v-if="li > 0" class="chain-arrow">→</div>
              <div class="chain-layer">
                <div v-for="j in layer" :key="j.id" class="chain-job" :class="[{ active: selectedJobId === j.id }, 'st-' + j.status]" @click="selectJob(j)">
              <div class="cj-name">{{ j.job_name || j.job_key || 'job' }}</div>
              <div class="kf-flex" style="gap:6px">
                <n-tag size="tiny" :bordered="false" :type="statusType[j.status] || 'info'">{{ statusText[j.status] || j.status }}</n-tag>
                <span class="kf-muted" style="font-size:11px">{{ jobDuration(j) }}</span>
              </div>
              <div class="kf-muted" style="font-size:11px">已完成 {{ jobSteps(j) }} 步</div>
            </div>
              </div>
            </template>
          </div>
          <div class="chain-arrow">→</div>
          <div class="chain-node">结束</div>
        </div>
      </n-card>

      <n-card v-if="selectedJob || jobDetail" size="small">
        <template #header><div class="kf-flex">
          <b>{{ jobDetail?.name || selectedJob?.job_name || selectedJob?.job_key || 'Job' }}</b>
          <n-tag v-if="selectedJob" size="tiny" :bordered="false" :type="statusType[selectedJob.status] || 'info'">{{ statusText[selectedJob.status] || selectedJob.status }}</n-tag>
          <n-button v-if="selectedJob" size="tiny" text type="primary" @click="router.push('/builds?id=' + selectedJob.id)">打开构建详情 →</n-button>
        </div></template>
        <div v-if="jobStepRows.length" class="chain-steps">
          <template v-for="(s, i) in jobStepRows" :key="i">
            <span class="chain-step" :class="'st-' + s.status">{{ s.name }}</span>
            <span v-if="i < jobStepRows.length - 1" class="chain-arrow">→</span>
          </template>
        </div>
        <div v-else class="kf-muted" style="margin-bottom:8px">暂无步骤状态</div>
        <pre class="kf-log" style="max-height:420px">{{ logText }}</pre>
      </n-card>
      <n-empty v-else description="点上方 job 查看单条链路" />
    </div>
    <n-empty v-else-if="!loading" description="运行记录不存在" />
  </div>
</template>

<style scoped>
.chain { display: flex; align-items: center; gap: 12px; overflow-x: auto; }
.chain-node { padding: 8px 14px; border-radius: 8px; background: #f1f5f9; font-weight: 600; font-size: 12px; border: 1px solid #e2e8f0; }
.chain-arrow { color: #94a3b8; }
.chain-stages { display: flex; align-items: center; gap: 12px; flex: 1; min-width: 0; }
.chain-layer { display: flex; flex-direction: column; gap: 10px; flex: 1; min-width: 180px; }
.chain-job { min-width: 0; border: 1px solid #e2e8f0; border-left: 3px solid #94a3b8; border-radius: 8px; padding: 8px 10px; cursor: pointer; background: #fff; display: flex; flex-direction: column; gap: 4px; }
.chain-job:hover { border-color: #93c5fd; }
.chain-job.active { box-shadow: 0 0 0 2px #bfdbfe; border-color: #2563eb; }
.chain-job.st-succeeded { border-left-color: #16a34a; }
.chain-job.st-failed { border-left-color: #dc2626; }
.chain-job.st-running, .chain-job.st-waiting_approval { border-left-color: #2563eb; }
.cj-name { font-weight: 600; font-size: 12px; }
.chain-steps { display: flex; flex-wrap: wrap; align-items: center; gap: 4px; margin-bottom: 10px; }
.chain-step { font-size: 11px; padding: 2px 8px; border-radius: 10px; border: 1px solid #cbd5e1; background: #f8fafc; }
.chain-step.st-succeeded { background: #f0fdf4; border-color: #86efac; color: #166534; }
.chain-step.st-failed { background: #fef2f2; border-color: #fca5a5; color: #b91c1c; }
.chain-step.st-running { background: #eff6ff; border-color: #93c5fd; color: #1d4ed8; }
</style>
