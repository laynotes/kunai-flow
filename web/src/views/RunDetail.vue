<script setup lang="ts">
import { computed, nextTick, onMounted, onUnmounted, reactive, ref, watch } from 'vue'
import { useRoute, useRouter } from 'vue-router'
import { useDialog, useMessage } from 'naive-ui'
import type { DropdownOption } from 'naive-ui'
import {
  ArrowLeft, RefreshCw, Copy, ChevronsDownUp, ChevronsUpDown, ChevronRight,
  ChevronDown, Check, X, ShieldCheck, AlertTriangle, ArrowUpRight
} from 'lucide-vue-next'
import BuildAiDiagnosis from '@/components/ai/BuildAiDiagnosis.vue'
import ApprovalDecisionModal from '@/components/common/ApprovalDecisionModal.vue'
import { api, errMsg, issueTicketUrl } from '@/api'
import { confirmDialog } from '@/confirm'
import { session } from '@/store'
import { toLocal } from '@/time'

const route = useRoute()
const router = useRouter()
const message = useMessage()
const dialog = useDialog()
const run = ref<any>(null)
const loading = ref(false)
const selectedJobId = ref('')
const jobDetail = ref<any>(null)
const jobLogs = ref<any[]>([])
const jobApprovalGates = ref<any[]>([])
const selectedStepName = ref<string | null>(null)
const expandedSteps = ref<Record<string, boolean>>({})
const logSearch = ref('')
const nowMs = ref(Date.now())
const approvalModal = reactive({
  show: false,
  mode: 'approve' as 'approve' | 'reject',
  buildId: '',
  stepIndex: 0,
  stepName: '',
  jobName: '',
  approvers: [] as string[],
  loading: false
})
let timer: number | undefined
let tickTimer: number | undefined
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

// SVG Bezier chain topology
const chainWrapRef = ref<HTMLElement | null>(null)
const hoverJobKey = ref('')
const expandedJobs = ref<Record<string, boolean>>({})
const chainSvg = reactive({ w: 800, h: 200 })
const chainEdges = ref<Array<{ id: string; d: string; active: boolean; failed: boolean }>>([])
let chainResizeObs: ResizeObserver | null = null
let chainRaf: number | null = null

const focusJobKey = computed(() => hoverJobKey.value || selectedJob.value?.job_key || '')

const relatedJobKeys = computed(() => {
  const fk = focusJobKey.value
  const jobs: any[] = run.value?.jobs || []
  const out = new Set<string>()
  if (!fk || !jobs.length) return out
  out.add(fk)
  const target = jobs.find((j: any) => j.job_key === fk)
  for (const nk of target?.needs || []) out.add(nk)
  for (const j of jobs) {
    if ((j.needs || []).includes(fk)) out.add(j.job_key)
  }
  return out
})

function drawChainEdges() {
  const wrap = chainWrapRef.value
  const jobs: any[] = run.value?.jobs || []
  if (!wrap || !jobs.length) { chainEdges.value = []; return }
  const wrapRect = wrap.getBoundingClientRect()
  chainSvg.w = Math.max(wrap.scrollWidth, wrap.clientWidth, 600)
  chainSvg.h = Math.max(wrap.scrollHeight, 120)

  const byKey = new Map<string, any>(jobs.map((j: any) => [j.job_key, j]))
  const depended = new Set<string>()
  for (const j of jobs) {
    for (const nk of j.needs || []) {
      if (byKey.has(nk) && nk !== j.job_key) depended.add(nk)
    }
  }

  const fk = focusJobKey.value
  const raw: Array<{ from: string; to: string; active: boolean; failed: boolean }> = []
  for (const j of jobs) {
    const validNeeds = (j.needs || []).filter((nk: string) => byKey.has(nk) && nk !== j.job_key)
    if (!validNeeds.length) {
      raw.push({ from: '__start__', to: j.job_key, active: fk === j.job_key, failed: j.status === 'failed' })
    } else {
      for (const nk of validNeeds) {
        const up = byKey.get(nk)
        raw.push({
          from: nk,
          to: j.job_key,
          active: fk === j.job_key || fk === nk,
          failed: j.status === 'failed' || up?.status === 'failed'
        })
      }
    }
    if (!depended.has(j.job_key)) {
      raw.push({ from: j.job_key, to: '__end__', active: fk === j.job_key, failed: j.status === 'failed' })
    }
  }

  function portPos(key: string, side: 'in' | 'out') {
    const el = wrap!.querySelector(`[data-rd-${side}="${CSS.escape(key)}"]`) as HTMLElement | null
    if (!el) return null
    const r = el.getBoundingClientRect()
    return {
      x: r.left - wrapRect.left + wrap!.scrollLeft + r.width / 2,
      y: r.top - wrapRect.top + wrap!.scrollTop + r.height / 2
    }
  }

  raw.sort((a, b) => Number(a.active) - Number(b.active) || Number(a.failed) - Number(b.failed))
  const edges: Array<{ id: string; d: string; active: boolean; failed: boolean }> = []
  for (const e of raw) {
    const p1 = portPos(e.from, 'out')
    const p2 = portPos(e.to, 'in')
    if (!p1 || !p2) continue
    const dx = Math.max(26, Math.abs(p2.x - p1.x) * 0.5)
    const d = `M ${p1.x.toFixed(1)} ${p1.y.toFixed(1)} C ${(p1.x + dx).toFixed(1)} ${p1.y.toFixed(1)}, ${(p2.x - dx).toFixed(1)} ${p2.y.toFixed(1)}, ${(p2.x - 6).toFixed(1)} ${p2.y.toFixed(1)}`
    edges.push({ id: `${e.from}->${e.to}`, d, active: e.active, failed: e.failed })
  }
  chainEdges.value = edges
}

function scheduleDrawChain() {
  if (chainRaf !== null) cancelAnimationFrame(chainRaf)
  chainRaf = requestAnimationFrame(() => {
    chainRaf = null
    nextTick(() => drawChainEdges())
  })
}

watch(chainWrapRef, (el) => {
  chainResizeObs?.disconnect()
  chainResizeObs = null
  if (el) {
    chainResizeObs = new ResizeObserver(scheduleDrawChain)
    chainResizeObs.observe(el)
    scheduleDrawChain()
  }
})
watch([run, selectedJobId, hoverJobKey, expandedJobs], scheduleDrawChain, { deep: true })

function jobDuration(j: any) {
  if (!j.started_at || !j.finished_at) return j.status === 'running' ? '进行中…' : '—'
  const ms = new Date(j.finished_at.replace(' ', 'T') + 'Z').getTime() - new Date(j.started_at.replace(' ', 'T') + 'Z').getTime()
  return isNaN(ms) ? '—' : `${Math.max(0.1, ms / 1000).toFixed(1)}s`
}
function jobSteps(j: any) {
  return (j.steps_state || []).filter((s: any) => s.status === 'succeeded' || s.status === 'warning' || s.status === 'failed').length
}
// 链路图里 job 内部步骤：steps_meta 给出完整步骤列表，steps_state 覆盖已执行/执行中的状态
function jobStepList(j: any) {
  const state: any[] = j.steps_state || []
  const meta: any[] = j.steps_meta || []
  const byIndex = new Map<number, any>()
  state.forEach((s, i) => byIndex.set(s.index ?? i, s))
  const base = meta.length ? meta : state
  return base.map((m: any, i: number) => {
    const s = byIndex.get(i)
    const pendingStatus = j.status === 'canceled' ? 'canceled' : j.status === 'failed' ? 'skipped' : 'pending'
    return {
      index: i,
      name: s?.name || m?.name || `步骤 ${i + 1}`,
      kind: s?.kind || m?.kind || '',
      status: s?.status || pendingStatus,
      duration_ms: Number(s?.duration_ms || 0)
    }
  })
}
function jobStepTotal(j: any) {
  return (j.steps_meta || []).length || (j.steps_state || []).length
}
function isJobExpanded(j: any) {
  if (j.job_key in expandedJobs.value) return expandedJobs.value[j.job_key]
  return (run.value?.jobs || []).length <= 3
}
function toggleJobExpand(j: any) {
  expandedJobs.value[j.job_key] = !isJobExpanded(j)
}
function expandAllJobs(open: boolean) {
  for (const j of run.value?.jobs || []) expandedJobs.value[j.job_key] = open
}
const allJobsExpanded = computed(() => (run.value?.jobs || []).length > 0 && (run.value?.jobs || []).every((j: any) => isJobExpanded(j)))
async function openJobStep(j: any, s: { name: string }) {
  if (selectedJobId.value !== j.id) await selectJob(j)
  jumpToStep(s.name)
}
function stepTimeText(s: { status: string; duration_ms: number }) {
  if (s.duration_ms) return fmtMs(s.duration_ms)
  if (s.status === 'running') return '进行中'
  if (s.status === 'waiting_approval') return '待审批'
  return ''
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

// Step duration breakdown for bottleneck bar (multi-segment theme palette)
const SEG_PALETTE = [
  'var(--kf-primary)',
  'var(--kf-node-test)',
  'var(--kf-purple-ink)',
  'var(--kf-node-deploy)',
  'var(--kf-node-gate)'
]
function stepSegColor(item: { status: string }, idx: number): string {
  if (item.status === 'failed') return 'var(--kf-danger-ink)'
  if (item.status === 'warning' || item.status === 'waiting_approval') return 'var(--kf-warn-ink)'
  return SEG_PALETTE[idx % SEG_PALETTE.length]
}

const stepDurations = computed(() => {
  const rows = jobStepRows.value.map((s: any) => ({
    name: s.name || `步骤 ${(s.index ?? 0) + 1}`,
    status: s.status || 'pending',
    ms: Number(s.duration_ms || 0)
  }))
  const total = rows.reduce((a, b) => a + b.ms, 0)
  return { total, items: rows.filter(r => r.ms > 0).map(r => ({ ...r, pct: total ? Math.max(6, Math.round((r.ms / total) * 100)) : 0 })) }
})

// Group logs accurately into init / steps / post-step collapsible accordion groups
type RunLogLine = { ts: string; line: string; stream: string }
type RunLogGroup = { key: string; index: number; name: string; status: string; duration_ms: number; totalLines: number; lines: RunLogLine[] }
const stepLogGroups = computed<RunLogGroup[]>(() => {
  const steps = jobStepRows.value
  const logs = jobLogs.value.slice(-2000)
  const q = logSearch.value.trim().toLowerCase()
  const filter = (raw: RunLogLine[]) => q ? raw.filter(l => l.line.toLowerCase().includes(q)) : raw
  if (!steps.length) return []

  const buckets = new Map<string, RunLogLine[]>()
  steps.forEach((s: any) => buckets.set(s.name, []))
  const initLogs: RunLogLine[] = []
  const postLogs: RunLogLine[] = []
  let seenStep = false

  for (const item of logs) {
    const entry: RunLogLine = { ts: String(item.ts ?? ''), line: String(item.line ?? ''), stream: String(item.stream || 'stdout') }
    const sn = String(item.step_name || '')
    if (sn && buckets.has(sn)) {
      seenStep = true
      buckets.get(sn)!.push(entry)
    } else if (!sn) {
      const m = entry.line.match(/^\[([^\]]+)\]\s/)
      if (m && buckets.has(m[1])) {
        seenStep = true
        buckets.get(m[1])!.push(entry)
      } else if (!seenStep) {
        initLogs.push(entry)
      } else {
        postLogs.push(entry)
      }
    } else {
      if (sn === 'collect-artifacts' || sn === 'cleanup') postLogs.push(entry)
      else (seenStep ? postLogs : initLogs).push(entry)
    }
  }

  const groups: RunLogGroup[] = []
  if (initLogs.length > 0) {
    const anyStepStarted = steps.some((s: any) => s.status && s.status !== 'pending')
    const initStatus = anyStepStarted
      ? 'succeeded'
      : jobDetail.value?.status === 'failed'
        ? 'failed'
        : jobDetail.value?.status === 'canceled'
          ? 'canceled'
          : jobDetail.value?.status === 'succeeded'
            ? 'succeeded'
            : 'running'
    groups.push({
      key: `${selectedJobId.value}|__init__`,
      index: -1,
      name: '初始化与准备',
      status: initStatus,
      duration_ms: 0,
      totalLines: initLogs.length,
      lines: filter(initLogs),
    })
  }
  steps.forEach((s: any, idx: number) => {
    const rawLines = buckets.get(s.name) || []
    const stepStatus = (s.kind === 'approval' && jobDetail.value?.status === 'waiting_approval' && (s.status === 'running' || s.status === 'waiting_approval'))
      ? 'waiting_approval'
      : (s.status || 'pending')
    groups.push({
      key: `${selectedJobId.value}|${s.name || idx}`,
      index: idx,
      name: s.name || `步骤 ${idx + 1}`,
      status: stepStatus,
      duration_ms: Number(s.duration_ms || 0),
      totalLines: rawLines.length,
      lines: filter(rawLines),
    })
  })
  if (postLogs.length > 0) {
    groups.push({
      key: `${selectedJobId.value}|__post__`,
      index: -2,
      name: '归档与收尾',
      status: jobDetail.value?.status === 'failed' ? 'warning' : jobDetail.value?.status === 'canceled' ? 'canceled' : 'succeeded',
      duration_ms: 0,
      totalLines: postLogs.length,
      lines: filter(postLogs),
    })
  }
  return groups
})

const failedStep = computed(() => jobStepRows.value.find((s: any) => s.status === 'failed') || null)
const showFailureBanner = computed(() => !!failedStep.value || jobDetail.value?.status === 'failed')
const failedBannerTitle = computed(() =>
  failedStep.value
    ? `失败根因速览 · 步骤「${failedStep.value.name}」异常退出`
    : '失败根因速览 · 阶段「初始化与环境准备」异常退出'
)
const failedSummaryLine = computed(() => {
  const isInit = !failedStep.value
  const grp = isInit
    ? stepLogGroups.value.find(g => g.index === -1)
    : stepLogGroups.value.find(g => g.name === failedStep.value.name)
  const lines: RunLogLine[] = grp?.lines.length
    ? grp.lines
    : jobLogs.value.map((l: any) => ({ ts: String(l.ts ?? ''), line: String(l.line || ''), stream: String(l.stream || 'stdout') }))
  const errLine = [...lines].reverse().find(l => l.stream === 'stderr' && !/^Cloning into\s/i.test(l.line.trim()))
  const hit = errLine || [...lines].reverse().find(l => /构建结束:\s*failed|检查未通过|fail|error|timeout|exception|exit code/i.test(l.line))
  return hit?.line || lines[lines.length - 1]?.line || (isInit ? '初始化或环境检查失败' : '步骤返回非零退出码')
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

function parseUtcMs(ts?: string | null): number {
  if (!ts) return NaN
  const normalized = ts.includes('T') ? ts : ts.replace(' ', 'T')
  const withZ = /Z|[+-]\d\d:\d\d$/.test(normalized) ? normalized : `${normalized}Z`
  return new Date(withZ).getTime()
}
function fmtShortDur(sec: number): string {
  const s = Math.max(0, Math.floor(sec))
  if (s < 60) return `${s}秒`
  const m = Math.floor(s / 60)
  if (m < 60) return `${m}分钟`
  const h = Math.floor(m / 60)
  const rm = m % 60
  return h < 24 ? (rm ? `${h}小时${rm}分` : `${h}小时`) : `${Math.floor(h / 24)}天${h % 24}小时`
}
function waitTextForGate(g: any): string {
  const start = parseUtcMs(g?.created_at)
  if (isNaN(start)) return ''
  const waited = Math.max(0, (nowMs.value - start) / 1000)
  let out = `已等 ${fmtShortDur(waited)}`
  const timeoutSecs = Number(g?.timeout_secs || 0)
  if (timeoutSecs > 0) {
    const remain = timeoutSecs - waited
    out += remain > 0 ? ` · 剩余 ${fmtShortDur(remain)}` : ' · 即将超时'
  }
  return out
}

// 跨分支聚合本轮所有待审批节点（优先使用后端 run.pending_approvals，回退当前分支 steps）
const runPendingApprovals = computed(() => {
  const fromRun: any[] = Array.isArray(run.value?.pending_approvals) ? run.value.pending_approvals : []
  if (fromRun.length) return fromRun
  if (!jobDetail.value) return []
  const rows = jobDetail.value.status === 'waiting_approval'
    ? jobStepRows.value.filter((s: any) => s.status === 'waiting_approval' || (s.kind === 'approval' && s.status === 'running'))
    : jobStepRows.value.filter((s: any) => s.status === 'waiting_approval')
  return rows.map((s: any) => {
    const g = jobApprovalGates.value.find(x => Number(x.step_index) === Number(s.index))
    return {
      build_id: jobDetail.value.id,
      job_name: selectedJob.value?.job_name || selectedJob.value?.job_key || '',
      step_index: Number(s.index),
      step_name: s.name,
      approvers: Array.isArray(s.meta?.approvers) ? s.meta.approvers : (g?.required_approvers || []),
      timeout_secs: g?.timeout_secs || 86400,
      created_at: g?.created_at || ''
    }
  })
})
const decidedGates = computed(() =>
  jobApprovalGates.value.filter(g => g.status && g.status !== 'pending')
)
function canApproveList(list: string[]): boolean {
  if (session.role === 'viewer') return false
  if (session.role === 'admin') return true
  return list.includes(session.username) || list.includes('role:' + session.role)
}
function formatApprovers(list: string[]): string {
  return list.length ? list.map((a: string) => a.startsWith('role:') ? `角色 ${a.slice(5)}` : a).join('、') : '任意管理员'
}
function openApprovalModal(item: any, mode: 'approve' | 'reject') {
  approvalModal.mode = mode
  approvalModal.buildId = item.build_id
  approvalModal.stepIndex = Number(item.step_index)
  approvalModal.stepName = item.step_name || `第 ${Number(item.step_index) + 1} 步`
  approvalModal.jobName = item.job_name || ''
  approvalModal.approvers = Array.isArray(item.approvers) ? item.approvers : []
  approvalModal.show = true
}
async function confirmApprovalDecision(comment: string) {
  approvalModal.loading = true
  try {
    await api.post(`/builds/${approvalModal.buildId}/approval`, {
      step_index: approvalModal.stepIndex,
      approve: approvalModal.mode === 'approve',
      comment: comment || undefined
    })
    message.success(approvalModal.mode === 'approve' ? '已批准通过，工作流已继续执行' : '已拒绝该审批节点')
    approvalModal.show = false
    window.dispatchEvent(new CustomEvent('kf:approvals-changed'))
    startPolling()
    await refresh()
  } catch (e) {
    message.error(errMsg(e))
  } finally {
    approvalModal.loading = false
  }
}

async function cancelSelectedJob() {
  if (!jobDetail.value) return
  if (!await confirmDialog(dialog, { title: '取消当前分支', content: `确认取消任务分支「${selectedJob.value?.job_name || selectedJob.value?.job_key || ''}」？`, positiveText: '确认取消', negativeText: '再想想' })) return
  try {
    await api.post(`/builds/${jobDetail.value.id}/cancel`)
    message.success('已发送取消指令')
    window.dispatchEvent(new CustomEvent('kf:approvals-changed'))
    await refresh()
  } catch (e) { message.error(errMsg(e)) }
}
async function cancelWholeRun() {
  if (!runId.value) return
  if (!await confirmDialog(dialog, { title: '取消整轮运行', content: '确认取消整轮工作流运行？等待中的审批单将同步置为已取消。', positiveText: '确认取消', negativeText: '再想想' })) return
  try {
    await api.post(`/runs/${runId.value}/cancel`)
    message.success('已取消整轮工作流')
    window.dispatchEvent(new CustomEvent('kf:approvals-changed'))
    await refresh()
  } catch (e) { message.error(errMsg(e)) }
}
const moreActionsOptions = computed<DropdownOption[]>(() => {
  const opts: DropdownOption[] = []
  if (jobDetail.value) opts.push({ key: 'retry_job', label: '重跑当前分支' })
  if (run.value?.pipeline_id) opts.push({ key: 'rerun_all', label: '重跑整个工作流' })
  if (isRunActive.value) {
    if (opts.length) opts.push({ type: 'divider', key: 'd1' })
    if (jobDetail.value && activeStatuses.includes(jobDetail.value.status) && (run.value?.jobs?.length || 0) > 1) {
      opts.push({ key: 'cancel_job', label: '取消当前分支' })
    }
    opts.push({ key: 'cancel_run', label: '取消整轮运行' })
  }
  return opts
})
function onMoreAction(key: string) {
  if (key === 'retry_job') retrySelectedJob(false)
  else if (key === 'rerun_all') rerunWholeWorkflow()
  else if (key === 'cancel_job') cancelSelectedJob()
  else if (key === 'cancel_run') cancelWholeRun()
}
async function rerunWholeWorkflow() {
  if (!run.value?.pipeline_id) return
  try {
    const r = await api.post(`/pipelines/${run.value.pipeline_id}/run`, {
      branch: run.value.branch || 'main',
      params: run.value.params || {},
    })
    message.success('已重跑整个工作流')
    if (r.run_id) router.push(`/runs/${r.run_id}`)
  } catch (e) { message.error(errMsg(e)) }
}
const runParamEntries = computed(() => {
  const p = run.value?.params
  if (!p || typeof p !== 'object') return []
  return Object.entries(p).filter(([, v]) => v !== '' && v !== null && v !== undefined)
})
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
  if (!showFailureBanner.value) return
  const targetName = failedStep.value ? failedStep.value.name : '初始化与准备'
  const grp = failedStep.value
    ? stepLogGroups.value.find(g => g.name === failedStep.value.name)
    : stepLogGroups.value.find(g => g.index === -1)
  const tail = (grp?.lines || []).slice(-40).map((l: any) => l.line).join('\n')
  const ctx = [
    `Pipeline: ${run.value?.pipeline_name || '-'} (Run #${runId.value.slice(0, 8)})`,
    `Branch: ${run.value?.branch || '-'}${run.value?.commit_sha ? ` @ ${run.value.commit_sha.slice(0, 7)}` : ''} | Job: ${selectedJob.value?.job_name || selectedJob.value?.job_key || '-'}`,
    `Failed Stage/Step: ${targetName}`,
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

let streamSeq = 0
function closeStream() { streamSeq++; if (es) { es.close(); es = null } }
async function openStream(id: string) {
  closeStream()
  const seq = streamSeq
  const url = await issueTicketUrl(`/api/builds/${id}/logs/stream`)
  if (seq !== streamSeq) return
  es = new EventSource(url)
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
    jobDetail.value = r.build; jobLogs.value = r.logs || []; jobApprovalGates.value = r.approval_gates || []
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
  window.addEventListener('resize', scheduleDrawChain)
  loading.value = true
  await refresh()
  loading.value = false
  if (isRunActive.value) startPolling()
  tickTimer = window.setInterval(() => { nowMs.value = Date.now() }, 30000)
  scheduleDrawChain()
})
onUnmounted(() => {
  stopPolling()
  if (tickTimer) clearInterval(tickTimer)
  closeStream()
  chainResizeObs?.disconnect()
  if (chainRaf !== null) cancelAnimationFrame(chainRaf)
  window.removeEventListener('resize', scheduleDrawChain)
})
</script>

<template>
  <div class="kf-page">
    <div class="kf-head">
      <div>
        <div class="kf-flex" style="gap:10px">
          <n-button size="small" @click="router.push('/pipelines')">
            <template #icon><ArrowLeft :size="14" :stroke-width="1.8" /></template>
            返回任务区
          </n-button>
          <h1 class="kf-title" style="margin:0">运行链路
            <n-tag v-if="run" size="small" :bordered="false" :type="statusType[run.status] || 'info'" style="vertical-align:middle">{{ statusText[run.status] || run.status }}</n-tag>
          </h1>
        </div>
        <div class="kf-sub" v-if="run" style="display:flex;align-items:center;flex-wrap:wrap;gap:6px">
          <span>{{ run.pipeline_name }} · {{ run.branch || '-' }}</span>
          <span v-if="run.commit_sha" class="kf-mono" style="font-size:11.5px;padding:0 5px;border-radius:4px;background:var(--kf-surface-soft);border:1px solid var(--kf-border)">@ {{ run.commit_sha.slice(0, 7) }}</span>
          <span>· 触发人 {{ run.trigger_by }} · {{ toLocal(run.created_at) }}</span>
          <span class="kf-mono">#{{ run.id.slice(0, 8) }}</span>
          <n-tag v-for="[k, v] in runParamEntries" :key="k" size="tiny" :bordered="false" class="kf-mono">{{ k }}={{ v }}</n-tag>
        </div>
      </div>
      <div class="kf-flex" style="gap:8px">
        <template v-if="run?.status === 'waiting_approval'">
          <n-dropdown v-if="moreActionsOptions.length" trigger="click" placement="bottom-end" :options="moreActionsOptions" @select="onMoreAction">
            <n-button size="small" icon-placement="right">
              更多操作
              <template #icon><ChevronDown :size="13" /></template>
            </n-button>
          </n-dropdown>
        </template>
        <template v-else-if="isRunActive">
          <n-button size="small" @click="cancelWholeRun">停止运行</n-button>
          <n-dropdown v-if="moreActionsOptions.length" trigger="click" placement="bottom-end" :options="moreActionsOptions" @select="onMoreAction">
            <n-button size="small" icon-placement="right">
              更多操作
              <template #icon><ChevronDown :size="13" /></template>
            </n-button>
          </n-dropdown>
        </template>
        <template v-else>
          <n-button v-if="jobDetail" size="small" @click="retrySelectedJob(false)">重跑当前分支</n-button>
          <n-button v-if="run?.pipeline_id" size="small" type="primary" @click="rerunWholeWorkflow">重跑整个工作流</n-button>
        </template>
        <n-button size="small" @click="refresh">
          <template #icon><RefreshCw :size="13" :stroke-width="1.8" /></template>
          刷新
        </n-button>
      </div>
    </div>

    <div v-if="run">
      <!-- 主题协调的人工审批决策卡（支持跨分支展示） -->
      <div v-if="runPendingApprovals.length" class="kf-approval-card" style="margin-bottom:14px">
        <div
          v-for="(item, idx) in runPendingApprovals"
          :key="`${item.build_id}:${item.step_index}`"
          class="kf-approval-card-head"
          :style="idx > 0 ? 'padding-top:10px;border-top:1px dashed var(--kf-border)' : ''"
        >
          <div class="kf-approval-card-left">
            <span class="kf-approval-badge"><ShieldCheck :size="15" :stroke-width="1.9" /></span>
            <div style="min-width:0">
              <div class="kf-approval-title">
                <span>等待人工审批：{{ item.step_name }}</span>
                <n-tag v-if="item.job_name && item.job_name !== run.pipeline_name" size="tiny" :bordered="false">{{ item.job_name }}</n-tag>
                <n-tag size="tiny" :bordered="false" type="warning">第 {{ Number(item.step_index) + 1 }} 步</n-tag>
              </div>
              <div class="kf-approval-meta">
                <span>审批人：<b>{{ formatApprovers(item.approvers || []) }}</b></span>
                <span v-if="waitTextForGate(item)" class="kf-num">· {{ waitTextForGate(item) }}</span>
                <span v-if="!canApproveList(item.approvers || [])">· 当前账号仅可查看</span>
                <n-button size="tiny" text type="primary" icon-placement="right" @click="router.push(`/approvals?id=wf:${item.build_id}:${item.step_index}`)">
                  审批中心
                  <template #icon><ArrowUpRight :size="11" /></template>
                </n-button>
              </div>
            </div>
          </div>
          <div class="kf-flex" style="gap:8px;flex-shrink:0">
            <n-button size="small" type="error" secondary :disabled="!canApproveList(item.approvers || [])" @click="openApprovalModal(item, 'reject')">
              <template #icon><X :size="13" :stroke-width="2.2" /></template>
              拒绝
            </n-button>
            <n-button size="small" type="primary" :disabled="!canApproveList(item.approvers || [])" @click="openApprovalModal(item, 'approve')">
              <template #icon><Check :size="13" :stroke-width="2.2" /></template>
              批准通过
            </n-button>
          </div>
        </div>
      </div>

      <!-- Failure Root-Cause Summary Card -->
      <div v-if="showFailureBanner" class="kf-approval-card is-danger" style="margin-bottom:14px">
        <div class="kf-approval-card-head">
          <div class="kf-approval-card-left">
            <span class="kf-approval-badge is-danger"><AlertTriangle :size="15" :stroke-width="1.9" /></span>
            <div style="min-width:0;flex:1">
              <div class="kf-approval-title">{{ failedBannerTitle }}</div>
              <code class="kf-mono fail-line" style="margin-top:6px">{{ failedSummaryLine }}</code>
            </div>
          </div>
          <div class="kf-flex" style="gap:6px;flex-shrink:0">
            <n-button size="tiny" secondary @click="copyAiErrorContext">复制错误上下文</n-button>
            <n-button size="tiny" type="error" secondary @click="retrySelectedJob(false)">重跑当前分支</n-button>
          </div>
        </div>
      </div>

      <BuildAiDiagnosis
        v-if="jobDetail && jobDetail.status === 'failed'"
        :build-id="jobDetail.id"
        :status="jobDetail.status"
      />

      <n-card size="small" title="总体链路与耗时占比" style="margin-bottom:14px">
        <template #header-extra>
          <n-button v-if="run.jobs?.length" size="tiny" quaternary @click="expandAllJobs(!allJobsExpanded)">
            <template #icon><component :is="allJobsExpanded ? ChevronsDownUp : ChevronsUpDown" :size="13" /></template>
            {{ allJobsExpanded ? '收起步骤' : '展开步骤' }}
          </n-button>
        </template>
        <div ref="chainWrapRef" class="chain-wrap">
          <svg class="chain-svg" :width="chainSvg.w" :height="chainSvg.h" :viewBox="`0 0 ${chainSvg.w} ${chainSvg.h}`">
            <defs>
              <marker id="rd-arrow" viewBox="0 0 10 10" refX="8.5" refY="5" markerWidth="6" markerHeight="6" orient="auto-start-reverse">
                <path d="M 0 1.5 L 10 5 L 0 8.5 z" style="fill: var(--kf-border-strong)" />
              </marker>
              <marker id="rd-arrow-active" viewBox="0 0 10 10" refX="8.5" refY="5" markerWidth="6.5" markerHeight="6.5" orient="auto-start-reverse">
                <path d="M 0 1.5 L 10 5 L 0 8.5 z" style="fill: var(--kf-primary)" />
              </marker>
              <marker id="rd-arrow-err" viewBox="0 0 10 10" refX="8.5" refY="5" markerWidth="6.5" markerHeight="6.5" orient="auto-start-reverse">
                <path d="M 0 1.5 L 10 5 L 0 8.5 z" style="fill: var(--kf-danger-ink)" />
              </marker>
            </defs>
            <g v-for="e in chainEdges" :key="e.id">
              <path
                v-if="e.active"
                :d="e.d"
                fill="none"
                :style="{ stroke: e.failed ? 'var(--kf-danger-bg)' : 'var(--kf-primary-soft)' }"
                stroke-width="6"
                stroke-linecap="round"
              />
              <path
                :d="e.d"
                fill="none"
                :style="{ stroke: e.failed ? 'var(--kf-danger-ink)' : e.active ? 'var(--kf-primary)' : 'var(--kf-border-strong)' }"
                :stroke-width="e.active || e.failed ? 2 : 1.5"
                :marker-end="e.failed ? 'url(#rd-arrow-err)' : e.active ? 'url(#rd-arrow-active)' : 'url(#rd-arrow)'"
              />
            </g>
          </svg>

          <div class="chain-row">
            <div class="chain-terminal start">
              <span>开始</span>
              <span data-rd-out="__start__" class="rd-port rd-out active" />
            </div>

            <div class="chain-stages">
              <div v-for="(layer, li) in jobLayers" :key="li" class="chain-layer">
                <div
                  v-for="j in layer"
                  :key="j.id"
                  class="chain-job"
                  :class="[{ active: selectedJobId === j.id, related: relatedJobKeys.has(j.job_key) }, 'st-' + j.status]"
                  @click="selectJob(j)"
                  @mouseenter="hoverJobKey = j.job_key"
                  @mouseleave="hoverJobKey = ''"
                >
                  <span :data-rd-in="j.job_key" class="rd-port rd-in" :class="{ active: selectedJobId === j.id || hoverJobKey === j.job_key }" />
                  <span :data-rd-out="j.job_key" class="rd-port rd-out" :class="{ active: selectedJobId === j.id || hoverJobKey === j.job_key }" />
                  <div class="cj-hd">
                    <div class="cj-title-wrap">
                      <span class="kf-status-dot" :class="j.status" />
                      <span class="cj-name">{{ j.job_name || j.job_key || 'job' }}</span>
                    </div>
                    <n-button v-if="j.status === 'failed'" size="tiny" type="primary" secondary @click.stop="retryJob(j.id, false)">重跑</n-button>
                  </div>
                  <div class="cj-meta">
                    <n-tag size="tiny" :bordered="false" :type="statusType[j.status] || 'info'">{{ statusText[j.status] || j.status }}</n-tag>
                    <span class="kf-muted kf-num" style="font-size:11px">{{ jobDuration(j) }}</span>
                    <button
                      v-if="jobStepTotal(j)"
                      type="button"
                      class="cj-toggle kf-num"
                      :class="{ open: isJobExpanded(j) }"
                      :title="isJobExpanded(j) ? '收起步骤' : '展开步骤'"
                      @click.stop="toggleJobExpand(j)"
                    >
                      {{ jobSteps(j) }}/{{ jobStepTotal(j) }} 步
                      <ChevronRight :size="12" :stroke-width="2" class="cj-chev" />
                    </button>
                    <span v-else class="kf-muted kf-num" style="font-size:11px;margin-left:auto">0 步</span>
                  </div>
                  <div v-if="isJobExpanded(j) && jobStepTotal(j)" class="cj-steps" @click.stop>
                    <div
                      v-for="s in jobStepList(j)"
                      :key="s.index"
                      class="cj-step"
                      :class="['st-' + s.status, { current: selectedJobId === j.id && selectedStepName === s.name }]"
                      :title="`${s.name} · ${statusText[s.status] || s.status}${s.duration_ms ? ' · ' + fmtMs(s.duration_ms) : ''}`"
                      @click="openJobStep(j, s)"
                    >
                      <span class="cj-step-idx kf-num">{{ s.index + 1 }}</span>
                      <span class="cj-step-name">{{ s.name }}</span>
                      <span class="cj-step-time kf-num">{{ stepTimeText(s) }}</span>
                    </div>
                  </div>
                </div>
              </div>
            </div>

            <div class="chain-terminal">
              <span data-rd-in="__end__" class="rd-port rd-in" />
              <span>结束</span>
            </div>
          </div>
        </div>

        <!-- Step Duration Bottleneck Bar (theme-harmonized multi-segment palette) -->
        <div v-if="stepDurations.total > 0" class="dur-wrap">
          <div class="kf-flex" style="justify-content:space-between;margin-bottom:6px">
            <span class="kf-muted">当前分支步骤耗时占比（点击定位展开）</span>
            <span class="kf-mono kf-muted">总计 {{ fmtMs(stepDurations.total) }}</span>
          </div>
          <div class="dur-bar">
            <div
              v-for="(item, idx) in stepDurations.items"
              :key="item.name"
              class="dur-seg"
              :style="{ width: item.pct + '%', background: stepSegColor(item, idx) }"
              :title="`${item.name} · ${fmtMs(item.ms)} (${item.pct}%)`"
              @click="jumpToStep(item.name)"
            />
          </div>
          <div class="kf-flex" style="margin-top:8px;gap:14px">
            <span v-for="(item, idx) in stepDurations.items" :key="item.name" class="dur-legend" @click="jumpToStep(item.name)">
              <i class="dur-dot" :style="{ background: stepSegColor(item, idx) }" />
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
              <n-input v-model:value="logSearch" size="small" clearable placeholder="搜索日志关键字" style="width:190px" />
              <n-button v-if="stepLogGroups.length" size="small" @click="expandAllSteps(true)">
                <template #icon><ChevronsUpDown :size="13" /></template>
                展开
              </n-button>
              <n-button v-if="stepLogGroups.length" size="small" @click="expandAllSteps(false)">
                <template #icon><ChevronsDownUp :size="13" /></template>
                折叠
              </n-button>
              <n-button size="small" @click="copyLogs">
                <template #icon><Copy :size="13" /></template>
                复制日志
              </n-button>
            </div>
          </div>
        </template>

        <!-- 已处理审批结论条 -->
        <div v-if="decidedGates.length" class="gate-history-strip">
          <div v-for="g in decidedGates" :key="g.step_index" class="gate-history-row">
            <n-tag size="tiny" :bordered="false" :type="g.status === 'approved' ? 'success' : g.status === 'canceled' ? 'default' : 'error'">
              {{ g.status === 'approved' ? '审批通过' : g.status === 'rejected' ? '审批拒绝' : g.status === 'expired' ? '审批超时' : '已取消' }}
            </n-tag>
            <span><b>{{ g.step_name || `第 ${Number(g.step_index) + 1} 步` }}</b></span>
            <span v-if="g.approver" class="kf-muted">· 处理人 {{ g.approver }}</span>
            <span v-if="g.decided_at" class="kf-muted kf-num">· {{ toLocal(g.decided_at) }}</span>
            <span v-if="g.comment" class="gate-history-comment">“{{ g.comment }}”</span>
          </div>
        </div>

        <!-- Collapsible Step-by-Step Log Waterfall -->
        <div v-if="stepLogGroups.length" class="step-log-list">
          <div v-for="g in stepLogGroups" :key="g.key" class="step-log-group" :class="{ active: selectedStepName === g.name }">
            <div class="step-log-head" @click="toggleStepOpen(g)">
              <div class="kf-flex" style="gap:8px">
                <ChevronDown v-if="isStepOpen(g)" :size="13" style="color:var(--kf-muted)" />
                <ChevronRight v-else :size="13" style="color:var(--kf-muted)" />
                <span class="step-dot" :class="'st-' + g.status" />
                <span class="step-title">{{ g.index >= 0 ? `${g.index + 1}. ` : '' }}{{ g.name }}</span>
                <span class="term-badge" :class="'st-' + g.status">{{ statusText[g.status] || g.status }}</span>
              </div>
              <div class="kf-flex kf-num" style="gap:8px;font-size:11.5px;color:var(--kf-muted)">
                <span>{{ g.totalLines }} 行</span>
                <span v-if="g.duration_ms > 0" style="color:var(--kf-ink-2);font-weight:500">· {{ fmtMs(g.duration_ms) }}</span>
              </div>
            </div>
            <div v-if="isStepOpen(g)" class="step-log-body">
              <template v-if="g.lines.length">
                <div v-for="(row, li) in g.lines" :key="li" class="log-row" :class="{ 'is-err': row.stream === 'stderr' && !/^Cloning into\s/i.test(row.line.trim()) }">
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

    <ApprovalDecisionModal
      v-model:show="approvalModal.show"
      :mode="approvalModal.mode"
      kind="workflow"
      :title="approvalModal.stepName"
      :subtitle="run?.pipeline_name || ''"
      :meta="[
        { label: '项目', value: run?.project_name || '' },
        { label: '分支', value: `${run?.branch || ''}${run?.commit_sha ? ` @${run.commit_sha.slice(0, 7)}` : ''}` },
        { label: '任务分支', value: approvalModal.jobName },
        { label: '发起人', value: run?.trigger_by || '' }
      ]"
      :loading="approvalModal.loading"
      @confirm="confirmApprovalDecision"
    />
  </div>
</template>

<style scoped>
.chain-wrap {
  position: relative;
  overflow-x: auto;
  overflow-y: hidden;
  padding: 18px 20px;
  border-radius: var(--kf-radius-sm);
  border: 1px solid var(--kf-border);
  background-color: var(--kf-bg);
  background-image: radial-gradient(var(--kf-canvas-dot) 1px, transparent 1px);
  background-size: 18px 18px;
}
.chain-svg {
  position: absolute;
  inset: 0;
  pointer-events: none;
  z-index: 1;
}
.chain-row {
  position: relative;
  z-index: 2;
  display: flex;
  align-items: center;
  justify-content: center;
  gap: 44px;
  min-width: max-content;
}
.chain-terminal {
  position: relative;
  padding: 7px 14px;
  border-radius: var(--kf-radius);
  background: var(--kf-surface);
  color: var(--kf-ink-2);
  font-weight: 600;
  font-size: 12px;
  border: 1px solid var(--kf-border-strong);
  flex-shrink: 0;
}
.chain-terminal.start {
  background: var(--kf-primary-soft);
  color: var(--kf-primary);
  border-color: var(--kf-primary-border);
}
.chain-stages {
  display: flex;
  align-items: center;
  justify-content: center;
  gap: 44px;
  flex: 1;
  min-width: 0;
}
.chain-layer {
  display: flex;
  flex-direction: column;
  gap: 10px;
  flex: 1 1 240px;
  min-width: 210px;
  max-width: 360px;
}
.chain-job {
  position: relative;
  min-width: 0;
  border: 1px solid var(--kf-border);
  border-radius: var(--kf-radius-sm);
  padding: 9px 11px;
  cursor: pointer;
  background: var(--kf-surface);
  display: flex;
  flex-direction: column;
  gap: 7px;
  transition: border-color 0.14s ease, box-shadow 0.14s ease;
}
.chain-job:hover,
.chain-job.related {
  border-color: var(--kf-primary-border);
}
.chain-job.active {
  border-color: var(--kf-primary);
  box-shadow: 0 0 0 2px var(--kf-primary-soft);
}
.rd-port {
  position: absolute;
  top: 50%;
  width: 7px;
  height: 7px;
  border-radius: 50%;
  background: var(--kf-surface);
  border: 1.5px solid var(--kf-border-strong);
  transform: translateY(-50%);
  transition: all 0.14s ease;
}
.rd-port.rd-in { left: -4px; }
.rd-port.rd-out { right: -4px; }
.rd-port.active,
.chain-job:hover .rd-port {
  width: 9px;
  height: 9px;
  border-color: var(--kf-primary);
  background: var(--kf-primary-soft);
}
.cj-hd {
  display: flex;
  justify-content: space-between;
  align-items: center;
  gap: 6px;
}
.cj-title-wrap {
  display: inline-flex;
  align-items: center;
  gap: 7px;
  min-width: 0;
}
.cj-name {
  font-weight: 600;
  font-size: 12.5px;
  color: var(--kf-ink);
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}
.cj-meta {
  display: flex;
  align-items: center;
  gap: 6px;
}
.cj-toggle {
  margin-left: auto;
  display: inline-flex;
  align-items: center;
  gap: 2px;
  padding: 1px 4px 1px 6px;
  border: 1px solid transparent;
  border-radius: 4px;
  background: transparent;
  color: var(--kf-muted);
  font-size: 11px;
  cursor: pointer;
  transition: background 0.12s ease, color 0.12s ease, border-color 0.12s ease;
}
.cj-toggle:hover,
.cj-toggle.open {
  color: var(--kf-primary);
  background: var(--kf-primary-soft);
}
.cj-chev { transition: transform 0.15s ease; }
.cj-toggle.open .cj-chev { transform: rotate(90deg); }
.cj-steps {
  display: flex;
  flex-direction: column;
  gap: 2px;
  padding-top: 7px;
  border-top: 1px dashed var(--kf-border);
  cursor: default;
}
.cj-step {
  position: relative;
  display: flex;
  align-items: center;
  gap: 8px;
  padding: 4px 6px;
  border-radius: 4px;
  font-size: 12px;
  color: var(--kf-ink-2);
  cursor: pointer;
  transition: background 0.12s ease;
}
.cj-step:hover { background: var(--kf-surface-soft); }
.cj-step.current { background: var(--kf-primary-soft); color: var(--kf-primary); }
/* 步骤之间的竖向连线 */
.cj-step + .cj-step::before {
  content: '';
  position: absolute;
  left: 14px;
  top: -5px;
  height: 8px;
  border-left: 1px solid var(--kf-border-strong);
}
.cj-step-idx {
  flex-shrink: 0;
  width: 17px;
  height: 17px;
  border-radius: 50%;
  display: inline-flex;
  align-items: center;
  justify-content: center;
  font-size: 10px;
  font-weight: 600;
  color: var(--kf-muted);
  background: var(--kf-surface);
  border: 1px solid var(--kf-border-strong);
}
.cj-step.st-succeeded .cj-step-idx { color: #fff; background: #16a34a; border-color: #16a34a; }
.cj-step.st-failed .cj-step-idx { color: #fff; background: #ef4444; border-color: #ef4444; }
.cj-step.st-warning .cj-step-idx,
.cj-step.st-waiting_approval .cj-step-idx { color: #fff; background: #f59e0b; border-color: #f59e0b; }
.cj-step.st-running .cj-step-idx { color: var(--kf-primary); border-color: var(--kf-primary); box-shadow: 0 0 0 2.5px var(--kf-primary-soft); }
.cj-step.st-skipped,
.cj-step.st-canceled { opacity: 0.55; }
.cj-step-name {
  flex: 1;
  min-width: 0;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}
.cj-step.st-pending .cj-step-name { color: var(--kf-muted); }
.cj-step-time {
  flex-shrink: 0;
  font-size: 11px;
  color: var(--kf-muted);
}
.cj-step.st-running .cj-step-time { color: var(--kf-primary); }

.fail-box { margin-top: 6px; }
.fail-line { display: block; background: var(--kf-term-bg); color: #fda4af; border: 1px solid var(--kf-term-border); padding: 8px 10px; border-radius: 6px; overflow-x: auto; white-space: pre-wrap; }

.gate-history-strip {
  margin-bottom: 10px;
  display: flex;
  flex-direction: column;
  gap: 5px;
}
.gate-history-row {
  display: flex;
  align-items: center;
  gap: 6px;
  flex-wrap: wrap;
  padding: 6px 10px;
  border-radius: var(--kf-radius-sm);
  background: var(--kf-surface-soft);
  border: 1px solid var(--kf-border);
  font-size: 12px;
}
.gate-history-comment {
  color: var(--kf-ink-2);
  font-style: normal;
}

.dur-wrap { margin-top: 14px; padding-top: 12px; border-top: 1px solid var(--kf-border); }
.dur-bar { height: 8px; border-radius: 99px; background: var(--kf-surface-soft); overflow: hidden; display: flex; gap: 3px; }
.dur-seg { height: 100%; border-radius: 99px; cursor: pointer; transition: opacity .15s; }
.dur-seg:hover { opacity: .82; }
.dur-legend { font-size: 11.5px; color: var(--kf-muted); cursor: pointer; display: inline-flex; align-items: center; gap: 6px; }
.dur-legend:hover { color: var(--kf-primary); }
.dur-legend b { color: var(--kf-ink-2); }
.dur-dot { width: 8px; height: 8px; border-radius: 2px; display: inline-block; flex-shrink: 0; }

.step-log-list { background: var(--kf-surface); border: 1px solid var(--kf-border); border-radius: var(--kf-radius-sm); overflow: hidden; }
.step-log-group + .step-log-group { border-top: 1px solid var(--kf-border); }
.step-log-group.active .step-log-head { background: var(--kf-primary-soft); }
.step-log-head { display: flex; align-items: center; justify-content: space-between; padding: 9px 14px; background: var(--kf-surface); cursor: pointer; user-select: none; transition: background .12s; }
.step-log-head:hover { background: var(--kf-surface-soft); }
.step-title { color: var(--kf-ink); font-size: 12.5px; font-weight: 600; }
.step-dot { width: 7px; height: 7px; border-radius: 99px; background: var(--kf-muted); }
.step-dot.st-succeeded { background: #16a34a; }
.step-dot.st-failed { background: #ef4444; }
.step-dot.st-running { background: var(--kf-primary); }
.step-dot.st-waiting_approval { background: #f59e0b; }

.term-badge {
  display: inline-flex;
  align-items: center;
  padding: 1px 6px;
  border-radius: 4px;
  font-size: 10.5px;
  font-weight: 500;
  background: var(--kf-surface-soft);
  color: var(--kf-muted);
  border: 1px solid var(--kf-border);
}
.term-badge.st-succeeded { background: var(--kf-success-bg); color: var(--kf-success-ink); border-color: var(--kf-success-border); }
.term-badge.st-failed { background: var(--kf-danger-bg); color: var(--kf-danger-ink); border-color: var(--kf-danger-border); }
.term-badge.st-running { background: var(--kf-primary-soft); color: var(--kf-primary); border-color: var(--kf-primary-border); }
.term-badge.st-waiting_approval { background: var(--kf-warn-bg); color: var(--kf-warn-ink); border-color: var(--kf-warn-border); }

.step-log-body { background: var(--kf-term-bg); padding: 8px 12px 12px; border-top: 1px solid var(--kf-term-border); max-height: 360px; overflow: auto; font-family: 'JetBrains Mono', Menlo, monospace; font-size: 12px; line-height: 1.65; }
.log-row { display: flex; gap: 10px; color: var(--kf-term-ink); padding: 0 4px; border-radius: 4px; }
.log-row.is-err { color: #fda4af; background: rgba(225, 29, 72, 0.16); }
.log-ln { width: 28px; text-align: right; color: var(--kf-term-muted); opacity: 0.7; user-select: none; flex-shrink: 0; }
.log-ts { color: var(--kf-term-muted); user-select: none; flex-shrink: 0; white-space: nowrap; }
.log-txt { white-space: pre-wrap; word-break: break-all; }
</style>
