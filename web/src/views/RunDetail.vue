<script setup lang="ts">
import { computed, onMounted, onUnmounted, ref, watch } from 'vue'
import { useRoute, useRouter } from 'vue-router'
import { useMessage } from 'naive-ui'
import { api, errMsg, tokenQuery } from '@/api'
import { session } from '@/store'
import { toLocal } from '@/time'

const route = useRoute()
const router = useRouter()
const message = useMessage()
const run = ref<any>(null)
const loading = ref(false)
const selectedJobId = ref('')
const jobDetail = ref<any>(null)
const jobLogs = ref<any[]>([])
const selectedStepName = ref<string | null>(null)
const expandedSteps = ref<Record<string, boolean>>({})
const logSearch = ref('')
let timer: number | undefined
let es: EventSource | null = null
let busy = false

const activeStatuses = ['queued', 'running', 'waiting_approval']
const statusText: Record<string, string> = { queued: '排队中', running: '运行中', succeeded: '成功', failed: '失败', canceled: '已取消', waiting_approval: '待审批', warning: '失败已忽略', skipped: '已跳过', pending: '等待中' }
const statusType: Record<string, any> = { queued: 'info', running: 'primary', succeeded: 'success', failed: 'error', canceled: 'warning', waiting_approval: 'warning', warning: 'warning', skipped: 'info', pending: 'info' }

const runId = computed(() => String(route.params.id || ''))
const selectedJob = computed(() => (run.value?.jobs || []).find((j: any) => j.id === selectedJobId.value))
const isRunActive = computed(() => !!run.value && activeStatuses.includes(run.value.status))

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

// Step duration breakdown for bottleneck bar
const stepDurations = computed(() => {
  const rows = jobStepRows.value.map((s: any) => ({
    name: s.name || `步骤 ${(s.index ?? 0) + 1}`,
    status: s.status || 'pending',
    ms: Number(s.duration_ms || 0)
  }))
  const total = rows.reduce((a, b) => a + b.ms, 0)
  return { total, items: rows.filter(r => r.ms > 0).map(r => ({ ...r, pct: total ? Math.max(6, Math.round((r.ms / total) * 100)) : 0 })) }
})

// Group logs by step for collapsible accordion waterfall
const stepLogGroups = computed(() => {
  const steps = jobStepRows.value
  const logs = jobLogs.value.slice(-2000)
  const q = logSearch.value.trim().toLowerCase()
  if (!steps.length) return []

  const buckets = new Map<string, { ts: string; line: string }[]>()
  steps.forEach((s: any) => buckets.set(s.name, []))
  let currentStep = steps[0]?.name || ''

  for (const item of logs) {
    const line = String(item.line ?? '')
    const explicit = item.step_name ? steps.find((s: any) => s.name === item.step_name) : null
    if (explicit) {
      currentStep = explicit.name
    } else {
      const matched = steps.find((s: any) => s.name && line.includes(s.name))
      if (matched) currentStep = matched.name
    }
    if (!buckets.has(currentStep)) buckets.set(currentStep, [])
    buckets.get(currentStep)!.push({ ts: String(item.ts ?? ''), line })
  }

  return steps.map((s: any, idx: number) => {
    const rawLines = buckets.get(s.name) || []
    const lines = q ? rawLines.filter(l => l.line.toLowerCase().includes(q)) : rawLines
    return {
      key: `${selectedJobId.value}|${s.name || idx}`,
      index: idx,
      name: s.name || `步骤 ${idx + 1}`,
      status: s.status || 'pending',
      duration_ms: Number(s.duration_ms || 0),
      totalLines: rawLines.length,
      lines
    }
  })
})

const failedStep = computed(() => jobStepRows.value.find((s: any) => s.status === 'failed') || null)
const failedSummaryLine = computed(() => {
  if (!failedStep.value) return ''
  const grp = stepLogGroups.value.find(g => g.name === failedStep.value.name)
  const lines = grp?.lines || jobLogs.value.map((l: any) => ({ ts: String(l.ts ?? ''), line: String(l.line || '') }))
  const hit = [...lines].reverse().find(l => /fail|error|timeout|exception|exit code/i.test(l.line))
  return hit?.line || lines[lines.length - 1]?.line || '步骤返回非零退出码'
})

function isStepOpen(g: { key: string; status: string; lines: any[] }) {
  if (logSearch.value.trim()) return g.lines.length > 0
  if (g.key in expandedSteps.value) return expandedSteps.value[g.key]
  return g.status === 'failed' || g.status === 'running' || g.status === 'waiting_approval'
}
function toggleStepOpen(g: { key: string; status: string; lines: any[] }) {
  expandedSteps.value[g.key] = !isStepOpen(g)
}
function expandAllSteps(open: boolean) {
  stepLogGroups.value.forEach(g => { expandedSteps.value[g.key] = open })
}
function jumpToStep(stepName: string) {
  stepLogGroups.value.forEach(g => { expandedSteps.value[g.key] = g.name === stepName })
  selectedStepName.value = stepName
}
function fmtMs(ms: number) {
  if (!ms) return '—'
  return ms >= 1000 ? `${(ms / 1000).toFixed(1)}s` : `${ms}ms`
}

const pendingApprovalSteps = computed(() => {
  if (!jobDetail.value) return []
  return jobDetail.value.status === 'waiting_approval'
    ? jobStepRows.value.filter((s: any) => s.status === 'waiting_approval' || (s.kind === 'approval' && s.status === 'running'))
    : jobStepRows.value.filter((s: any) => s.status === 'waiting_approval')
})
function stepApprovers(s: any): string[] { return Array.isArray(s.meta?.approvers) ? s.meta.approvers : [] }
function canApproveStep(s: any): boolean {
  if (session.role === 'viewer') return false
  if (session.role === 'admin') return true
  const list = stepApprovers(s)
  return list.includes(session.username) || list.includes('role:' + session.role)
}
function approverText(s: any): string {
  const list = stepApprovers(s)
  return list.length ? list.map((a: string) => a.startsWith('role:') ? `角色 ${a.slice(5)}` : a).join('、') : '任意管理员'
}
async function decideStep(stepIndex: number, approve: boolean) {
  if (!jobDetail.value) return
  try {
    await api.post(`/builds/${jobDetail.value.id}/approval`, { step_index: stepIndex, approve })
    message.success(approve ? '已批准，继续执行后续节点' : '已拒绝该节点')
    startPolling()
    await refresh()
  } catch (e) { message.error(errMsg(e)) }
}

async function cancelSelectedJob() {
  if (!jobDetail.value) return
  try {
    await api.post(`/builds/${jobDetail.value.id}/cancel`)
    message.success('已发送取消指令')
    await refresh()
  } catch (e) { message.error(errMsg(e)) }
}
async function retryJob(jobId: string, fromFailed: boolean) {
  try {
    const r = await api.post(`/builds/${jobId}/retry`, { from_failed: fromFailed })
    message.success(r.run_id ? '已重跑该任务（新建运行）' : fromFailed ? '已从失败步骤重跑' : '已全部重跑')
    if (r.run_id) router.push(`/runs/${r.run_id}`)
    else router.push(`/builds?id=${r.build_id}`)
  } catch (e) { message.error(errMsg(e)) }
}
function retrySelectedJob(fromFailed: boolean) {
  if (jobDetail.value) retryJob(jobDetail.value.id, fromFailed)
}

const flatLogText = computed(() => {
  let list = jobLogs.value.slice(-1500)
  const q = logSearch.value.trim().toLowerCase()
  if (q) list = list.filter((l: any) => String(l.line || '').toLowerCase().includes(q))
  return list.map((l: any) => l.line).join('\n') || '（暂无匹配日志）'
})

async function copyLogs() {
  try { await navigator.clipboard.writeText(flatLogText.value); message.success('已复制当前日志') } catch { message.warning('复制失败') }
}
async function copyAiErrorContext() {
  if (!failedStep.value) return
  const grp = stepLogGroups.value.find(g => g.name === failedStep.value.name)
  const tail = (grp?.lines || []).slice(-40).map((l: any) => l.line).join('\n')
  const ctx = [
    `Pipeline: ${run.value?.pipeline_name || '-'} (Run #${runId.value.slice(0, 8)})`,
    `Branch: ${run.value?.branch || '-'} | Job: ${selectedJob.value?.job_name || selectedJob.value?.job_key || '-'}`,
    `Failed Step: ${failedStep.value.name}`,
    `Summary: ${failedSummaryLine.value}`,
    `--- Recent Logs ---`,
    tail || flatLogText.value.slice(-2000)
  ].join('\n')
  try {
    await navigator.clipboard.writeText(ctx)
    message.success('已复制结构化失败上下文（可直接粘贴给 AI 排查）')
  } catch {
    message.warning('复制失败')
  }
}

function closeStream() { if (es) { es.close(); es = null } }
function openStream(id: string) {
  closeStream()
  es = new EventSource(`/api/builds/${id}/logs/stream?token=${tokenQuery()}`)
  es.onmessage = (ev) => {
    try {
      const item = JSON.parse(ev.data)
      if (item.seq && !jobLogs.value.some(l => l.seq === item.seq)) {
        jobLogs.value.push(item)
        if (jobLogs.value.length > 5000) jobLogs.value.splice(0, jobLogs.value.length - 5000)
      }
    } catch { /* ignore */ }
  }
}

function stopPolling() { if (timer) { clearInterval(timer); timer = undefined } }
function startPolling() {
  if (!timer) timer = window.setInterval(refresh, 2500)
}

async function loadRun() {
  if (!runId.value) return
  try {
    const r = await api.get(`/runs/${runId.value}`)
    run.value = r
    if (!selectedJobId.value && r.jobs?.length) {
      const pick = r.jobs.find((j: any) => j.status === 'waiting_approval' || j.status === 'running' || j.status === 'failed') || r.jobs[0]
      selectedJobId.value = pick.id
    }
    if (!activeStatuses.includes(r.status)) {
      stopPolling()
      closeStream()
    }
  } catch { /* 保留上一帧 */ }
}
async function loadJob() {
  if (!selectedJobId.value) return
  try {
    const r = await api.get(`/builds/${selectedJobId.value}`)
    jobDetail.value = r.build; jobLogs.value = r.logs || []
    if (jobDetail.value && activeStatuses.includes(jobDetail.value.status)) {
      if (!es) openStream(jobDetail.value.id)
    } else {
      closeStream()
    }
  } catch { /* ignore */ }
}
async function selectJob(j: any) {
  selectedJobId.value = j.id
  selectedStepName.value = null
  jobDetail.value = null; jobLogs.value = []
  closeStream()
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
  selectedStepName.value = null
  jobDetail.value = null; jobLogs.value = []
  closeStream()
  startPolling()
  refresh()
})

onMounted(async () => {
  const qj = String(route.query.job || '')
  if (qj) selectedJobId.value = qj
  loading.value = true
  await refresh()
  loading.value = false
  if (isRunActive.value) startPolling()
})
onUnmounted(() => { stopPolling(); closeStream() })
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
      <div class="kf-flex" style="gap:8px">
        <n-button v-if="jobDetail && activeStatuses.includes(jobDetail.status)" size="small" type="warning" @click="cancelSelectedJob">取消当前任务</n-button>
        <n-button v-if="jobDetail" size="small" @click="retrySelectedJob(false)">重跑当前任务</n-button>
        <n-button v-if="jobDetail && failedStep" size="small" type="primary" secondary @click="retrySelectedJob(true)">从失败步骤重跑</n-button>
        <n-button size="small" @click="refresh">刷新</n-button>
      </div>
    </div>

    <div v-if="run">
      <n-alert v-if="pendingApprovalSteps.length" type="warning" title="工作流已暂停，等待人工审批" style="margin-bottom:14px">
        <div v-for="s in pendingApprovalSteps" :key="s.index" class="kf-flex" style="margin-top:8px;justify-content:space-between">
          <span>审批节点：<b>{{ s.name }}</b>（第 {{ Number(s.index) + 1 }} 步）· 审批人：<b>{{ approverText(s) }}</b></span>
          <div class="kf-flex">
            <n-button size="small" type="success" :disabled="!canApproveStep(s)" @click="decideStep(Number(s.index), true)">批准通过</n-button>
            <n-button size="small" type="error" :disabled="!canApproveStep(s)" @click="decideStep(Number(s.index), false)">拒绝</n-button>
          </div>
        </div>
      </n-alert>

      <!-- Failure Root-Cause Summary Card -->
      <n-alert v-if="failedStep" type="error" :title="`失败根因速览 · 步骤「${failedStep.name}」异常退出`" style="margin-bottom:14px">
        <div class="fail-box">
          <code class="kf-mono fail-line">{{ failedSummaryLine }}</code>
          <div class="kf-flex" style="margin-top:8px">
            <n-button size="tiny" type="error" @click="retrySelectedJob(true)">从失败步骤重试</n-button>
            <n-button size="tiny" secondary @click="copyAiErrorContext">复制错误上下文给 AI</n-button>
          </div>
        </div>
      </n-alert>

      <n-card size="small" title="总体链路与耗时占比" style="margin-bottom:14px">
        <div class="chain">
          <div class="chain-node">开始</div>
          <div class="chain-arrow">→</div>
          <div class="chain-stages">
            <template v-for="(layer, li) in jobLayers" :key="li">
              <div v-if="li > 0" class="chain-arrow">→</div>
              <div class="chain-layer">
                <div v-for="j in layer" :key="j.id" class="chain-job" :class="[{ active: selectedJobId === j.id }, 'st-' + j.status]" @click="selectJob(j)">
                  <div class="kf-flex" style="justify-content:space-between;align-items:center;gap:6px">
                    <div class="cj-name">{{ j.job_name || j.job_key || 'job' }}</div>
                    <n-button v-if="j.status === 'failed'" size="tiny" type="primary" secondary @click.stop="retryJob(j.id, false)">重跑</n-button>
                  </div>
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

        <!-- Step Duration Bottleneck Bar -->
        <div v-if="stepDurations.total > 0" class="dur-wrap">
          <div class="kf-flex" style="justify-content:space-between;margin-bottom:6px">
            <span class="kf-muted">当前分支步骤耗时占比（点击定位展开）</span>
            <span class="kf-mono kf-muted">总计 {{ fmtMs(stepDurations.total) }}</span>
          </div>
          <div class="dur-bar">
            <div
              v-for="item in stepDurations.items"
              :key="item.name"
              class="dur-seg"
              :class="'st-' + item.status"
              :style="{ width: item.pct + '%' }"
              :title="`${item.name} · ${fmtMs(item.ms)} (${item.pct}%)`"
              @click="jumpToStep(item.name)"
            />
          </div>
          <div class="kf-flex" style="margin-top:6px;gap:12px">
            <span v-for="item in stepDurations.items" :key="item.name" class="dur-legend" @click="jumpToStep(item.name)">
              <i class="dur-dot" :class="'st-' + item.status" />
              {{ item.name }} <b class="kf-mono">{{ fmtMs(item.ms) }} ({{ item.pct }}%)</b>
            </span>
          </div>
        </div>
      </n-card>

      <n-card v-if="selectedJob || jobDetail" size="small">
        <template #header>
          <div class="kf-flex" style="justify-content:space-between;width:100%">
            <div class="kf-flex">
              <b>{{ jobDetail?.name || selectedJob?.job_name || selectedJob?.job_key || 'Job' }}</b>
              <n-tag v-if="selectedJob" size="tiny" :bordered="false" :type="statusType[selectedJob.status] || 'info'">{{ statusText[selectedJob.status] || selectedJob.status }}</n-tag>
              <n-button v-if="selectedJob" size="tiny" text type="primary" @click="router.push('/builds?id=' + selectedJob.id)">打开构建详情 →</n-button>
            </div>
            <div class="kf-flex" style="gap:6px">
              <n-input v-model:value="logSearch" size="tiny" clearable placeholder="搜索日志关键字（自动展开命中）" style="width:200px" />
              <n-button v-if="stepLogGroups.length" size="tiny" @click="expandAllSteps(true)">全部展开</n-button>
              <n-button v-if="stepLogGroups.length" size="tiny" @click="expandAllSteps(false)">全部折叠</n-button>
              <n-button size="tiny" @click="copyLogs">复制日志</n-button>
            </div>
          </div>
        </template>

        <!-- Collapsible Step-by-Step Log Waterfall -->
        <div v-if="stepLogGroups.length" class="step-log-list">
          <div v-for="g in stepLogGroups" :key="g.key" class="step-log-group" :class="{ active: selectedStepName === g.name }">
            <div class="step-log-head" @click="toggleStepOpen(g)">
              <div class="kf-flex" style="gap:8px">
                <span class="kf-mono" style="width:12px;color:#94a3b8">{{ isStepOpen(g) ? '▾' : '▸' }}</span>
                <span class="step-dot" :class="'st-' + g.status" />
                <span class="step-title">{{ g.index + 1 }}. {{ g.name }}</span>
                <n-tag size="tiny" :bordered="false" :type="statusType[g.status] || 'info'">{{ statusText[g.status] || g.status }}</n-tag>
              </div>
              <div class="kf-flex kf-mono" style="gap:10px;font-size:11px;color:#94a3b8">
                <span>{{ g.totalLines }} 行</span>
                <span style="color:#cbd5e1">{{ fmtMs(g.duration_ms) }}</span>
              </div>
            </div>
            <div v-if="isStepOpen(g)" class="step-log-body">
              <template v-if="g.lines.length">
                <div v-for="(row, li) in g.lines" :key="li" class="log-row" :class="{ 'is-err': /fail|error|timeout/i.test(row.line) }">
                  <span class="log-ln">{{ li + 1 }}</span>
                  <span class="log-ts">{{ toLocal(row.ts) }}</span>
                  <span class="log-txt">{{ row.line }}</span>
                </div>
              </template>
              <div v-else class="kf-muted" style="padding:4px 20px">（无匹配日志输出）</div>
            </div>
          </div>
        </div>
        <pre v-else class="kf-log" style="max-height:460px">{{ flatLogText }}</pre>
      </n-card>
      <n-empty v-else description="点上方 job 查看单条链路" />
    </div>
    <n-empty v-else-if="!loading" description="运行记录不存在" />
  </div>
</template>

<style scoped>
.chain { display: flex; align-items: center; gap: 12px; overflow-x: auto; }
.chain-node { padding: 8px 14px; border-radius: 8px; background: var(--kf-surface-soft); font-weight: 600; font-size: 12px; border: 1px solid var(--kf-border); }
.chain-arrow { color: var(--kf-muted); }
.chain-stages { display: flex; align-items: center; gap: 12px; flex: 1; min-width: 0; }
.chain-layer { display: flex; flex-direction: column; gap: 10px; flex: 1; min-width: 180px; }
.chain-job { min-width: 0; border: 1px solid var(--kf-border); border-left: 3px solid var(--kf-border-strong); border-radius: var(--kf-radius-sm); padding: 8px 10px; cursor: pointer; background: var(--kf-surface); display: flex; flex-direction: column; gap: 4px; }
.chain-job:hover { border-color: var(--kf-primary-border); }
.chain-job.active { box-shadow: 0 0 0 2px var(--kf-primary-soft); border-color: var(--kf-primary); }
.chain-job.st-succeeded { border-left-color: #16a34a; }
.chain-job.st-failed { border-left-color: #ef4444; }
.chain-job.st-running, .chain-job.st-waiting_approval { border-left-color: var(--kf-primary); }
.cj-name { font-weight: 600; font-size: 12px; color: var(--kf-ink); }
.fail-box { margin-top: 6px; }
.fail-line { display: block; background: #0b1120; color: #fda4af; padding: 8px 10px; border-radius: 6px; overflow-x: auto; white-space: pre-wrap; }
.dur-wrap { margin-top: 12px; padding-top: 10px; border-top: 1px solid var(--kf-border); }
.dur-bar { height: 10px; border-radius: 99px; background: var(--kf-surface-soft); overflow: hidden; display: flex; gap: 2px; }
.dur-seg { height: 100%; cursor: pointer; transition: opacity .15s; background: #22c55e; }
.dur-seg:hover { opacity: .82; }
.dur-seg.st-failed { background: #ef4444; }
.dur-seg.st-running { background: var(--kf-primary); }
.dur-legend { font-size: 11px; color: var(--kf-muted); cursor: pointer; display: inline-flex; align-items: center; gap: 5px; }
.dur-legend:hover { color: var(--kf-primary); }
.dur-dot { width: 8px; height: 8px; border-radius: 2px; display: inline-block; background: #22c55e; }
.dur-dot.st-failed { background: #ef4444; }
.dur-dot.st-running { background: var(--kf-primary); }
.step-log-list { background: #0b1120; border: 1px solid #1e293b; border-radius: 10px; overflow: hidden; }
.step-log-group + .step-log-group { border-top: 1px solid #1e293b; }
.step-log-group.active .step-log-head { background: rgba(37, 99, 235, 0.16); }
.step-log-head { display: flex; align-items: center; justify-content: space-between; padding: 9px 14px; cursor: pointer; user-select: none; transition: background .12s; }
.step-log-head:hover { background: #111827; }
.step-title { color: #f1f5f9; font-size: 12px; font-weight: 600; }
.step-dot { width: 8px; height: 8px; border-radius: 99px; background: #64748b; }
.step-dot.st-succeeded { background: #22c55e; }
.step-dot.st-failed { background: #ef4444; }
.step-dot.st-running { background: #3b82f6; }
.step-dot.st-waiting_approval { background: #f59e0b; }
.step-log-body { padding: 6px 12px 12px; border-top: 1px solid #1e293b; max-height: 360px; overflow: auto; font-family: 'JetBrains Mono', Menlo, monospace; font-size: 12px; line-height: 1.65; }
.log-row { display: flex; gap: 10px; color: #cbd5e1; padding: 0 4px; border-radius: 4px; }
.log-row.is-err { color: #fda4af; background: rgba(225, 29, 72, 0.16); }
.log-ln { width: 28px; text-align: right; color: #475569; user-select: none; flex-shrink: 0; }
.log-ts { color: #64748b; user-select: none; flex-shrink: 0; white-space: nowrap; }
.log-txt { white-space: pre-wrap; word-break: break-all; }
</style>
