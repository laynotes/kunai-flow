<script setup lang="ts">
import { computed, nextTick, onMounted, onUnmounted, ref, watch } from 'vue'
import { useRoute, useRouter } from 'vue-router'
import { useMessage } from 'naive-ui'
import { ChevronRight, ChevronDown, RefreshCw, Search, ExternalLink, Copy, ChevronsUpDown, ChevronsDownUp, Trash2, Sparkles, ShieldCheck, Check, X, ArrowUpRight } from 'lucide-vue-next'
import { useDialog } from 'naive-ui'
import KfTable from '@/components/common/KfTable.vue'
import BuildAiDiagnosis from '@/components/ai/BuildAiDiagnosis.vue'
import ApprovalDecisionModal from '@/components/common/ApprovalDecisionModal.vue'
import { confirmDialog } from '@/confirm'
import { api, downloadWithTicket, errMsg, issueTicketUrl } from '@/api'
import { toLocal, timeAgo } from '@/time'
import { session } from '@/store'

const route = useRoute()
const router = useRouter()
const message = useMessage()
const dialog = useDialog()
const diagRef = ref<InstanceType<typeof BuildAiDiagnosis> | null>(null)
const showRetention = ref(false)
const retentionLoading = ref(false)
const retentionSaving = ref(false)
const retentionRunning = ref(false)
const retentionStats = ref({ total_builds: 0, total_artifacts: 0, artifacts_bytes: 0 })
const retentionForm = ref({
  build_retention_days: 30,
  max_builds_per_pipeline: 100,
  artifact_retention_days: 14,
  enabled: true,
  last_run_at: '',
  last_summary: '',
})
const retentionReport = ref<any>(null)
const isAdmin = computed(() => session.role === 'admin')

function fmtBytes(bytes: number) {
  if (!bytes || bytes <= 0) return '0 B'
  if (bytes < 1024) return `${bytes} B`
  if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(1)} KiB`
  if (bytes < 1024 * 1024 * 1024) return `${(bytes / (1024 * 1024)).toFixed(2)} MiB`
  return `${(bytes / (1024 * 1024 * 1024)).toFixed(2)} GiB`
}

async function openRetentionModal() {
  showRetention.value = true
  retentionReport.value = null
  retentionLoading.value = true
  try {
    const res = await api.get('/retention/policy')
    if (res?.policy) {
      retentionForm.value = {
        build_retention_days: Number(res.policy.build_retention_days || 30),
        max_builds_per_pipeline: Number(res.policy.max_builds_per_pipeline || 100),
        artifact_retention_days: Number(res.policy.artifact_retention_days || 14),
        enabled: res.policy.enabled !== false,
        last_run_at: res.policy.last_run_at || '',
        last_summary: res.policy.last_summary || '',
      }
    }
    if (res?.stats) retentionStats.value = res.stats
  } catch (e) {
    message.error(errMsg(e))
  } finally {
    retentionLoading.value = false
  }
}

async function saveRetentionPolicy() {
  retentionSaving.value = true
  try {
    const res = await api.put('/retention/policy', {
      build_retention_days: Math.round(retentionForm.value.build_retention_days),
      max_builds_per_pipeline: Math.round(retentionForm.value.max_builds_per_pipeline),
      artifact_retention_days: Math.round(retentionForm.value.artifact_retention_days),
      enabled: retentionForm.value.enabled,
    })
    if (res?.stats) retentionStats.value = res.stats
    message.success('保留清理策略已保存')
  } catch (e) {
    message.error(errMsg(e))
  } finally {
    retentionSaving.value = false
  }
}

async function runRetentionCleanup(dryRun: boolean) {
  if (!dryRun) {
    const ok = await confirmDialog(dialog, {
      title: '执行构建与制品清理',
      content: '将按当前策略删除过期构建、日志及磁盘制品（运行中任务及各环境最近成功部署的回滚目标会被自动保护）。确认继续？',
      positiveText: '立即清理',
      negativeText: '取消',
    })
    if (!ok) return
  }
  retentionRunning.value = true
  try {
    const rep = await api.post('/retention/run', { dry_run: dryRun })
    retentionReport.value = rep
    if (dryRun) {
      message.info(`预览：可清理构建 ${rep.deleted_builds} 条、制品 ${rep.deleted_artifacts} 个`)
    } else {
      message.success(`清理完成：释放 ${fmtBytes(rep.freed_bytes)}`)
      load()
      openRetentionModal()
      retentionReport.value = rep
    }
  } catch (e) {
    message.error(errMsg(e))
  } finally {
    retentionRunning.value = false
  }
}

function triggerQuickDiagnose() {
  drawerTab.value = 'status'
  nextTick(() => {
    diagRef.value?.runDiagnosis(!!diagRef.value?.diagnosis)
  })
}
const builds = ref<any[]>([])
const filterStatus = ref<string | null>(null)
const showDrawer = ref(false)
const drawerTab = ref<'status' | 'logs'>('status')
const detail = ref<any>(null)
const logs = ref<LogLine[]>([])
const artifacts = ref<any[]>([])
const selectedId = ref('')
const sseConnected = ref(false)
const logSearch = ref('')
const expandedLogKeys = ref<Record<string, boolean>>({})
const focusedLogKey = ref('')
const showDep = ref(false)
const envList = ref<any[]>([])
const depEnvId = ref<string | null>(null)
const liveCount = ref(0)
const searchKw = ref(localStorage.getItem('kf_builds_search') || '')
const filterProject = ref<string | null>(localStorage.getItem('kf_builds_project') || null)
const filterBranch = ref<string | null>(localStorage.getItem('kf_builds_branch') || null)
const groupByRun = ref(localStorage.getItem('kf_builds_group') !== '0')
const expandedRuns = ref<Set<string>>(new Set())
const page = ref(1)
const pageSize = ref(20)

watch([searchKw, filterProject, filterBranch], () => {
  localStorage.setItem('kf_builds_search', searchKw.value)
  localStorage.setItem('kf_builds_project', filterProject.value || '')
  localStorage.setItem('kf_builds_branch', filterBranch.value || '')
})
watch(groupByRun, v => localStorage.setItem('kf_builds_group', v ? '1' : '0'))
watch([searchKw, filterProject, filterBranch, filterStatus, pageSize, groupByRun], () => { page.value = 1 })

let timer: number | undefined
let es: EventSource | null = null

interface LogLine {
  seq: number
  ts: string
  stream: string
  line: string
  step_name?: string
}
interface LogTimelineNode {
  key: string
  title: string
  kind: string
  status: string
  duration_ms: number
  startTs: string
  totalLines: number
  lines: LogLine[]
}

const statusType: Record<string, 'success' | 'error' | 'info' | 'primary' | 'warning'> = {
  queued: 'info', running: 'primary', succeeded: 'success', failed: 'error', canceled: 'warning',
  waiting_approval: 'warning', warning: 'warning', skipped: 'info', pending: 'info'
}
const statusText: Record<string, string> = {
  queued: '排队中', running: '运行中', succeeded: '成功', failed: '失败', canceled: '已取消',
  waiting_approval: '待审批', warning: '失败已忽略', skipped: '已跳过', pending: '等待中'
}
const activeStatuses = ['queued', 'running', 'waiting_approval']
const statusOptions = [
  { label: '成功', value: 'succeeded' }, { label: '失败', value: 'failed' },
  { label: '运行中', value: 'running' }, { label: '排队中', value: 'queued' }, { label: '待审批', value: 'waiting_approval' }
]
const projectOptions = computed(() => [...new Set(builds.value.map(b => b.project_name).filter(Boolean))].map(v => ({ label: v, value: v })))
const branchOptions = computed(() => [...new Set(builds.value.map(b => b.branch).filter(Boolean))].map(v => ({ label: v, value: v })))

function buildDurationMs(b: any): number {
  if (!b.finished_at || !b.started_at) return -1
  const ms = new Date(b.finished_at.replace(' ', 'T') + 'Z').getTime() - new Date(b.started_at.replace(' ', 'T') + 'Z').getTime()
  return isNaN(ms) ? -1 : Math.max(100, ms)
}
function fmtDur(ms: number, status: string) {
  if (ms < 0) return status === 'running' ? '进行中' : '—'
  if (ms < 60_000) return `${(ms / 1000).toFixed(1)}s`
  const totalSec = Math.floor(ms / 1000)
  if (totalSec < 3600) {
    const m = Math.floor(totalSec / 60)
    const s = totalSec % 60
    return s ? `${m}m ${s}s` : `${m}m`
  }
  const h = Math.floor(totalSec / 3600)
  const m = Math.floor((totalSec % 3600) / 60)
  return m ? `${h}h ${m}m` : `${h}h`
}
function displayTitle(b: any) {
  const base = b.pipeline_name || '已删除的流水线'
  if (b.job_name && b.job_name !== base) return `${base} · ${b.job_name}`
  return base
}
function aggregateStatus(jobs: any[]): string {
  const sts = jobs.map(j => j.status)
  if (sts.includes('waiting_approval')) return 'waiting_approval'
  if (sts.includes('running')) return 'running'
  if (sts.includes('queued')) return 'queued'
  if (sts.includes('failed')) return 'failed'
  if (sts.includes('canceled')) return 'canceled'
  return 'succeeded'
}

const filteredBuilds = computed(() => builds.value
  .filter(b => (!filterProject.value || b.project_name === filterProject.value))
  .filter(b => (!filterBranch.value || b.branch === filterBranch.value))
  .filter(b => {
    if (!searchKw.value.trim()) return true
    const kw = searchKw.value.trim().toLowerCase()
    return [b.id, b.run_id, b.project_name, b.pipeline_name, b.job_name, b.branch, b.commit_sha, b.trigger_by].some(v => String(v || '').toLowerCase().includes(kw))
  })
  .map(b => ({
    ...b,
    shortId: b.id.slice(0, 8),
    displayName: displayTitle(b),
    project_name: b.project_name || '已删除项目',
    durMs: buildDurationMs(b),
    duration: fmtDur(buildDurationMs(b), b.status)
  })))

// Grouped entries: each run_id collapses into 1 batch row (with expandable jobs)
const groupedEntries = computed(() => {
  if (!groupByRun.value) {
    return filteredBuilds.value.map(b => ({ isGroup: false, key: b.id, build: b }))
  }
  const seen = new Set<string>()
  const out: any[] = []
  const byRun = new Map<string, any[]>()
  for (const b of filteredBuilds.value) {
    if (b.run_id) {
      if (!byRun.has(b.run_id)) byRun.set(b.run_id, [])
      byRun.get(b.run_id)!.push(b)
    }
  }
  for (const b of filteredBuilds.value) {
    if (!b.run_id) {
      out.push({ isGroup: false, key: b.id, build: b })
      continue
    }
    if (seen.has(b.run_id)) continue
    seen.add(b.run_id)
    const jobs = byRun.get(b.run_id)!
    if (jobs.length === 1) {
      out.push({ isGroup: false, key: jobs[0].id, build: jobs[0] })
      continue
    }
    const status = aggregateStatus(jobs)
    const okCount = jobs.filter(j => j.status === 'succeeded').length
    const maxMs = Math.max(-1, ...jobs.map(j => j.durMs))
    out.push({
      isGroup: true,
      key: `run:${b.run_id}`,
      run_id: b.run_id,
      shortId: b.run_id.slice(0, 8),
      project_name: b.project_name,
      pipeline_name: b.pipeline_name || '已删除的流水线',
      branch: b.branch,
      status,
      jobs,
      okCount,
      duration: fmtDur(maxMs, status),
      trigger_by: b.trigger_by,
      started_at: b.started_at
    })
  }
  return out
})

const pagedEntries = computed(() => {
  const start = (page.value - 1) * pageSize.value
  return groupedEntries.value.slice(start, start + pageSize.value)
})
const totalPages = computed(() => Math.max(1, Math.ceil(groupedEntries.value.length / pageSize.value)))
watch(totalPages, tp => { if (page.value > tp) page.value = tp })

function toggleRunExpand(runId: string) {
  const next = new Set(expandedRuns.value)
  if (next.has(runId)) next.delete(runId)
  else next.add(runId)
  expandedRuns.value = next
}

const artifactCols = [
  { title: '名称', key: 'name' }, { title: '大小', key: 'size_text', width: 100 },
  { title: 'SHA-256', key: 'shortSha', width: 130 }, { title: '下载', key: 'dl', width: 80 }
]

const stepRows = computed(() => {
  if (!detail.value) return []
  const done: any[] = detail.value.steps_state || []
  const meta: any[] = detail.value.steps_meta || []
  const byIndex = new Map<number, any>()
  done.forEach((s, i) => byIndex.set(s.index ?? i, s))
  return meta.map((m, i) => {
    const d = byIndex.get(i)
    return d
      ? { ...d, meta: m }
      : { name: m.name, kind: m.kind, index: i, status: detail.value.status === 'canceled' ? 'canceled' : 'pending', duration_ms: 0, exit_code: 0, meta: m }
  })
})
const pendingApprovalSteps = computed(() => detail.value?.status === 'waiting_approval' ? stepRows.value.filter(s => s.status === 'waiting_approval' || (s.kind === 'approval' && s.status === 'running')) : stepRows.value.filter(s => s.status === 'waiting_approval'))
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
const canApproveAny = computed(() => pendingApprovalSteps.value.some(s => canApproveStep(s)))
const stepChips = computed(() => stepRows.value.filter(s => s.status !== 'skipped'))

const logTimelineNodes = computed<LogTimelineNode[]>(() => {
  const steps = stepRows.value
  const allLogs = logs.value
  const q = logSearch.value.trim().toLowerCase()
  const filterLines = (raw: LogLine[]) => q ? raw.filter(l => String(l.line || '').toLowerCase().includes(q)) : raw
  const firstTime = (raw: LogLine[]) => raw.length ? toLocal(raw[0].ts).slice(11) : ''

  const stepNameSet = new Set(steps.map(s => s.name).filter(Boolean))
  const hasExplicitStepNames = allLogs.some(l => l.step_name && stepNameSet.has(l.step_name))
  const preLogs: LogLine[] = []
  const postLogs: LogLine[] = []
  const stepBuckets = new Map<string, LogLine[]>()
  for (const s of steps) {
    if (s.name) stepBuckets.set(s.name, [])
  }

  if (steps.length > 0) {
    if (hasExplicitStepNames) {
      let seenStep = false
      for (const item of allLogs) {
        if (item.step_name && stepBuckets.has(item.step_name)) {
          seenStep = true
          stepBuckets.get(item.step_name)!.push(item)
        } else if (!item.step_name) {
          const m = String(item.line || '').match(/^\[([^\]]+)\]\s/)
          if (m && stepBuckets.has(m[1])) {
            seenStep = true
            stepBuckets.get(m[1])!.push(item)
          } else if (!seenStep) {
            preLogs.push(item)
          } else {
            postLogs.push(item)
          }
        } else {
          ;(seenStep ? postLogs : preLogs).push(item)
        }
      }
    } else {
      let currentStep = ''
      for (const item of allLogs) {
        const line = String(item.line || '')
        const matched = steps.find(s => s.name && line.includes(s.name))
        if (matched) currentStep = matched.name
        if (currentStep && stepBuckets.has(currentStep)) {
          stepBuckets.get(currentStep)!.push(item)
        } else {
          preLogs.push(item)
        }
      }
    }
  } else {
    preLogs.push(...allLogs)
  }

  const nodes: LogTimelineNode[] = []
  if (preLogs.length > 0 || (steps.length === 0 && allLogs.length > 0)) {
    const anyStepStarted = steps.some(s => s.status && s.status !== 'pending')
    const initStatus = anyStepStarted
      ? 'succeeded'
      : detail.value?.status === 'failed'
        ? 'failed'
        : detail.value?.status === 'canceled'
          ? 'canceled'
          : detail.value?.status === 'succeeded'
            ? 'succeeded'
            : 'running'
    nodes.push({
      key: '__init__',
      title: steps.length ? '初始化与准备' : '构建日志',
      kind: 'init',
      status: initStatus,
      duration_ms: 0,
      startTs: firstTime(preLogs),
      totalLines: preLogs.length,
      lines: filterLines(preLogs)
    })
  }

  steps.forEach((s, idx) => {
    const raw = (s.name && stepBuckets.get(s.name)) || []
    nodes.push({
      key: 'step:' + (s.index ?? idx),
      title: s.name || `步骤 ${idx + 1}`,
      kind: s.kind || 'step',
      status: s.kind === 'approval' && detail.value?.status === 'waiting_approval' ? 'waiting_approval' : (s.status || 'pending'),
      duration_ms: Number(s.duration_ms || 0),
      startTs: firstTime(raw),
      totalLines: raw.length,
      lines: filterLines(raw)
    })
  })

  if (postLogs.length > 0) {
    const postStatus = detail.value?.status === 'failed'
      ? 'failed'
      : detail.value?.status === 'canceled'
        ? 'canceled'
        : activeStatuses.includes(detail.value?.status)
          ? 'running'
          : 'succeeded'
    nodes.push({
      key: '__post__',
      title: '产物归档与收尾',
      kind: 'finish',
      status: postStatus,
      duration_ms: 0,
      startTs: firstTime(postLogs),
      totalLines: postLogs.length,
      lines: filterLines(postLogs)
    })
  }

  return nodes
})

function kindLabel(kind: string) {
  if (kind === 'init') return '准备'
  if (kind === 'finish') return '收尾'
  return kind
}
function fmtStepMs(ms: number) {
  if (!ms) return ''
  return ms >= 1000 ? `${(ms / 1000).toFixed(1)}s` : `${ms}ms`
}
function isLogNodeOpen(node: LogTimelineNode, idx: number) {
  if (logSearch.value.trim()) return node.lines.length > 0
  if (node.key in expandedLogKeys.value) return expandedLogKeys.value[node.key]
  return idx === 0
}
function toggleLogNode(node: LogTimelineNode, idx: number) {
  expandedLogKeys.value[node.key] = !isLogNodeOpen(node, idx)
}
function expandAllLogNodes(open: boolean) {
  const next: Record<string, boolean> = {}
  for (const n of logTimelineNodes.value) next[n.key] = open
  expandedLogKeys.value = next
}
function jumpToStepLog(stepIndex: number) {
  const key = 'step:' + stepIndex
  drawerTab.value = 'logs'
  focusedLogKey.value = key
  const next: Record<string, boolean> = {}
  for (const n of logTimelineNodes.value) next[n.key] = n.key === key
  next[key] = true
  expandedLogKeys.value = next
  nextTick(() => {
    document.getElementById('tl-node-' + key)?.scrollIntoView({ behavior: 'smooth', block: 'nearest' })
  })
}
async function copyAllLogs() {
  if (!logs.value.length) return message.warning('暂无可复制的日志')
  try {
    const text = logs.value.map(l => `${toLocal(l.ts)} ${l.line}`).join('\n')
    await navigator.clipboard.writeText(text)
    message.success('已复制全部日志')
  } catch {
    message.error('复制失败，请手动选择日志')
  }
}

const approvalModal = ref({
  show: false,
  mode: 'approve' as 'approve' | 'reject',
  stepIndex: 0,
  stepName: '',
  loading: false
})
function openBuildApprovalModal(s: any, mode: 'approve' | 'reject') {
  approvalModal.value = {
    show: true,
    mode,
    stepIndex: Number(s.index),
    stepName: s.name || `第 ${Number(s.index) + 1} 步`,
    loading: false
  }
}
async function confirmBuildApproval(comment: string) {
  if (!detail.value) return
  approvalModal.value.loading = true
  try {
    await api.post(`/builds/${detail.value.id}/approval`, {
      step_index: approvalModal.value.stepIndex,
      approve: approvalModal.value.mode === 'approve',
      comment: comment || undefined
    })
    message.success(approvalModal.value.mode === 'approve' ? '已批准，继续执行后续节点' : '已拒绝该节点')
    approvalModal.value.show = false
    window.dispatchEvent(new CustomEvent('kf:approvals-changed'))
    await loadDetail(detail.value.id)
  } catch (e) { message.error(errMsg(e)) }
  finally { approvalModal.value.loading = false }
}

async function load() {
  builds.value = await api.get('/builds', { limit: 5000, ...(filterStatus.value ? { status: filterStatus.value } : {}) })
}
async function loadDetail(id: string) {
  const r = await api.get(`/builds/${id}`)
  detail.value = r.build; logs.value = r.logs; artifacts.value = r.artifacts.map((a: any) => ({ ...a, shortSha: a.sha256.slice(0, 12) + '…' }))
}
let streamSeq = 0
function closeStream() {
  streamSeq++
  if (es) { es.close(); es = null }
  sseConnected.value = false
}
async function openStream(id: string) {
  closeStream()
  const seq = streamSeq
  const url = await issueTicketUrl(`/api/builds/${id}/logs/stream`)
  if (seq !== streamSeq) return
  es = new EventSource(url)
  sseConnected.value = true
  es.onmessage = (ev) => {
    try {
      const item = JSON.parse(ev.data)
      if (item.seq) {
        liveCount.value++
        if (!logs.value.some(l => l.seq === item.seq)) logs.value.push(item)
        if (logs.value.length > 5000) logs.value.splice(0, logs.value.length - 5000)
      }
    } catch { /* ignore */ }
  }
}
function openBuild(row: any, initialTab: 'status' | 'logs' = 'status') {
  selectedId.value = row.id
  drawerTab.value = initialTab
  logSearch.value = ''
  expandedLogKeys.value = {}
  focusedLogKey.value = ''
  detail.value = null; logs.value = []; artifacts.value = []
  showDrawer.value = true
  liveCount.value = 0
  loadDetail(row.id).then(() => {
    if (detail.value && activeStatuses.includes(detail.value.status)) openStream(row.id)
  })
}
function refreshOpen() {
  if (showDrawer.value && selectedId.value) {
    loadDetail(selectedId.value)
    if (detail.value && !activeStatuses.includes(detail.value.status)) closeStream()
    else if (!es) openStream(selectedId.value)
  }
}
onMounted(async () => {
  await load()
  if (route.query.id) openBuild({ id: String(route.query.id) })
  timer = window.setInterval(() => { load(); refreshOpen() }, 3000)
})
onUnmounted(() => { if (timer) clearInterval(timer); closeStream() })

async function cancel(b: any) {
  try { await api.post(`/builds/${b.id}/cancel`); message.success('已发送取消指令'); load() } catch (e) { message.error(errMsg(e)) }
}
async function retry(id: string, fromFailed: boolean) {
  try {
    const r = await api.post(`/builds/${id}/retry`, { from_failed: fromFailed })
    message.success('已重跑构建')
    openBuild({ id: r.build_id })
    load()
  } catch (e) { message.error(errMsg(e)) }
}
async function openDeploy(b: any) {
  try {
    envList.value = await api.get('/environments', { project_id: b.project_id })
    depEnvId.value = envList.value[0]?.id || null
    showDep.value = true
  } catch (e) { message.error(errMsg(e)) }
}
async function doDeploy() {
  if (!depEnvId.value || !detail.value) return message.warning('请选择环境')
  try {
    await api.post('/deployments', { build_id: detail.value.id, environment_id: depEnvId.value, strategy: 'rolling' })
    message.success('已创建部署任务（需审批的环境会进入待审批状态）')
    showDep.value = false
  } catch (e) { message.error(errMsg(e)) }
}
</script>

<template>
  <div class="kf-page">
    <div class="kf-head">
      <div><h1 class="kf-title">构建记录</h1></div>
      <div class="kf-flex">
        <span class="kf-muted kf-num">共 {{ groupedEntries.length }} 条</span>
        <n-button size="small" @click="openRetentionModal">
          <template #icon><Trash2 :size="13" /></template>
          清理策略
        </n-button>
        <n-button size="small" @click="load">
          <template #icon><RefreshCw :size="13" /></template>
          刷新
        </n-button>
      </div>
    </div>

    <div class="kf-flex" style="justify-content:space-between;flex-wrap:wrap;gap:10px;margin-bottom:12px">
      <div class="kf-flex" style="gap:10px">
        <n-button-group size="small">
          <n-button :type="groupByRun ? 'primary' : 'default'" @click="groupByRun = true">按批次聚合</n-button>
          <n-button :type="!groupByRun ? 'primary' : 'default'" @click="groupByRun = false">全部任务明细</n-button>
        </n-button-group>
      </div>
      <div class="kf-flex" style="flex-wrap:wrap">
        <n-input v-model:value="searchKw" clearable placeholder="搜索构建 ID / 项目 / 分支 / 触发人" size="small" style="width:270px">
          <template #prefix><Search :size="13" style="color:var(--kf-muted)" /></template>
        </n-input>
        <n-select v-model:value="filterProject" :options="projectOptions" clearable placeholder="全部项目" size="small" style="width:128px" />
        <n-select v-model:value="filterBranch" :options="branchOptions" clearable placeholder="全部分支" size="small" style="width:110px" />
        <n-select v-model:value="filterStatus" :options="statusOptions" clearable placeholder="全部状态" size="small" style="width:116px" @update:value="load" />
      </div>
    </div>

    <n-card size="small" content-style="padding: 0">
      <div class="bt-wrap">
        <table class="bt-table">
          <thead>
            <tr>
              <th style="width:110px">构建 / 批次</th>
              <th style="width:140px">项目</th>
              <th>工作流 / 任务进度</th>
              <th style="width:110px">分支</th>
              <th style="width:92px">状态</th>
              <th style="width:96px">耗时</th>
              <th style="width:130px">触发人</th>
              <th style="width:170px">开始时间</th>
              <th style="width:90px;text-align:right">操作</th>
            </tr>
          </thead>
          <tbody>
            <template v-for="entry in pagedEntries" :key="entry.key">
              <tr v-if="entry.isGroup" class="bt-row bt-group" @click="toggleRunExpand(entry.run_id)">
                <td class="kf-mono">
                  <span class="bt-expand">
                    <ChevronDown v-if="expandedRuns.has(entry.run_id)" :size="14" />
                    <ChevronRight v-else :size="14" />
                    {{ entry.shortId }}
                  </span>
                </td>
                <td>{{ entry.project_name }}</td>
                <td>
                  <div class="bt-name-cell">
                    <b>{{ entry.pipeline_name }}</b>
                    <span class="bt-job-dots" :title="`${entry.okCount}/${entry.jobs.length} 任务成功`">
                      <span v-for="j in entry.jobs" :key="j.id" class="kf-status-dot" :class="j.status" :title="`${j.job_name || j.job_key || 'job'}: ${statusText[j.status] || j.status}`" />
                      <span class="kf-muted kf-num" style="font-size:11px">{{ entry.jobs.length }} 任务</span>
                    </span>
                  </div>
                </td>
                <td class="kf-mono">{{ entry.branch || '—' }}</td>
                <td><n-tag size="tiny" :bordered="false" :type="statusType[entry.status] || 'info'">{{ statusText[entry.status] || entry.status }}</n-tag></td>
                <td class="kf-num kf-muted">{{ entry.duration }}</td>
                <td class="kf-muted">{{ entry.trigger_by }}</td>
                <td class="kf-num kf-muted" :title="timeAgo(entry.started_at)">{{ toLocal(entry.started_at) }}</td>
                <td style="text-align:right">
                  <n-button size="tiny" text type="primary" @click.stop="router.push('/runs/' + entry.run_id)">
                    链路 <ExternalLink :size="11" style="margin-left:3px" />
                  </n-button>
                </td>
              </tr>
              <template v-if="entry.isGroup && expandedRuns.has(entry.run_id)">
                <tr v-for="jb in entry.jobs" :key="jb.id" class="bt-row bt-sub" @click="openBuild(jb)">
                  <td class="kf-mono bt-sub-indent">{{ jb.shortId }}</td>
                  <td class="kf-muted">{{ jb.project_name }}</td>
                  <td><span class="bt-sub-name">{{ jb.job_name || jb.job_key || jb.displayName }}</span></td>
                  <td class="kf-mono kf-muted">{{ jb.branch || '—' }}</td>
                  <td><n-tag size="tiny" :bordered="false" :type="statusType[jb.status] || 'info'">{{ statusText[jb.status] || jb.status }}</n-tag></td>
                  <td class="kf-num kf-muted">{{ jb.duration }}</td>
                  <td class="kf-muted">{{ jb.trigger_by }}</td>
                  <td class="kf-num kf-muted" :title="timeAgo(jb.started_at)">{{ toLocal(jb.started_at) }}</td>
                  <td style="text-align:right"><n-button size="tiny" text type="primary" @click.stop="openBuild(jb, 'logs')">日志</n-button></td>
                </tr>
              </template>
              <tr v-else-if="!entry.isGroup" class="bt-row" @click="openBuild(entry.build, 'status')">
                <td class="kf-mono">{{ entry.build.shortId }}</td>
                <td>{{ entry.build.project_name }}</td>
                <td :class="{ 'kf-muted': entry.build.pipeline_name === '已删除的流水线' }">{{ entry.build.displayName }}</td>
                <td class="kf-mono">{{ entry.build.branch || '—' }}</td>
                <td><n-tag size="tiny" :bordered="false" :type="statusType[entry.build.status] || 'info'">{{ statusText[entry.build.status] || entry.build.status }}</n-tag></td>
                <td class="kf-num kf-muted">{{ entry.build.duration }}</td>
                <td class="kf-muted">{{ entry.build.trigger_by }}</td>
                <td class="kf-num kf-muted" :title="timeAgo(entry.build.started_at)">{{ toLocal(entry.build.started_at) }}</td>
                <td style="text-align:right"><n-button size="tiny" text type="primary" @click.stop="openBuild(entry.build, 'status')">详情</n-button></td>
              </tr>
            </template>
            <tr v-if="!pagedEntries.length">
              <td colspan="9" class="bt-empty">没有匹配的构建记录</td>
            </tr>
          </tbody>
        </table>
      </div>
      <div v-if="groupedEntries.length" class="bt-pager">
        <span class="kf-muted kf-num">共 {{ groupedEntries.length }} 条</span>
        <n-pagination v-model:page="page" v-model:page-size="pageSize" :item-count="groupedEntries.length" :page-sizes="[20, 50, 100]" show-size-picker size="small" />
      </div>
    </n-card>

    <n-drawer :show="showDrawer" :width="820" placement="right" @update:show="(v: boolean) => { showDrawer = v; if (!v) closeStream() }">
      <n-drawer-content :title="detail ? `${detail.pipeline_name || ''} · ${detail.id.slice(0, 8)}` : '构建详情'" closable>
        <template v-if="detail">
          <div class="kf-flex" style="margin-bottom:14px">
            <n-tag size="small" :bordered="false" :type="statusType[detail.status] || 'info'">{{ statusText[detail.status] || detail.status }}</n-tag>
            <span class="kf-muted">{{ detail.branch }} @ {{ detail.commit_sha || '本地' }} · {{ detail.trigger_by }}</span>
            <span style="flex:1" />
            <n-button v-if="detail.status === 'failed'" size="small" type="primary" secondary @click="triggerQuickDiagnose">
              <template #icon><Sparkles :size="13" /></template>
              AI 诊断
            </n-button>
            <n-button v-if="activeStatuses.includes(detail.status)" size="small" type="warning" secondary @click="cancel(detail)">取消构建</n-button>
            <n-button size="small" @click="retry(detail.id, false)">{{ detail.run_id ? '重跑此任务' : '全部重跑' }}</n-button>
            <n-button v-if="!detail.run_id" size="small" :disabled="!detail.steps_state?.some((s: any) => s.status === 'failed')" @click="retry(detail.id, true)">从失败步骤重跑</n-button>
            <n-button v-if="detail.status === 'succeeded'" size="small" type="primary" @click="openDeploy(detail)">部署此构建</n-button>
          </div>

          <div v-if="pendingApprovalSteps.length" class="kf-approval-card" style="margin-bottom:14px">
            <div v-for="(s, idx) in pendingApprovalSteps" :key="s.index" class="kf-approval-card-head" :style="idx > 0 ? 'padding-top:10px;border-top:1px dashed var(--kf-border)' : ''">
              <div class="kf-approval-card-left">
                <span class="kf-approval-badge"><ShieldCheck :size="15" :stroke-width="1.9" /></span>
                <div style="min-width:0">
                  <div class="kf-approval-title">
                    <span>等待人工审批：{{ s.name }}</span>
                    <n-tag size="tiny" :bordered="false" type="warning">第 {{ Number(s.index) + 1 }} 步</n-tag>
                  </div>
                  <div class="kf-approval-meta">
                    <span>审批人：<b>{{ approverText(s) }}</b></span>
                    <span>· {{ canApproveAny ? '通过后继续执行后续节点' : '当前账号仅可查看' }}</span>
                    <n-button size="tiny" text type="primary" icon-placement="right" @click="router.push(`/approvals?id=wf:${detail.id}:${s.index}`)">
                      审批中心
                      <template #icon><ArrowUpRight :size="11" /></template>
                    </n-button>
                  </div>
                </div>
              </div>
              <div class="kf-flex" style="gap:8px;flex-shrink:0">
                <n-button size="small" type="error" secondary :disabled="!canApproveStep(s)" @click="openBuildApprovalModal(s, 'reject')">
                  <template #icon><X :size="13" :stroke-width="2.2" /></template>
                  拒绝
                </n-button>
                <n-button size="small" type="primary" :disabled="!canApproveStep(s)" @click="openBuildApprovalModal(s, 'approve')">
                  <template #icon><Check :size="13" :stroke-width="2.2" /></template>
                  批准通过
                </n-button>
              </div>
            </div>
          </div>

          <n-tabs v-model:value="drawerTab" type="line" size="small" class="drawer-tabs">
            <n-tab-pane name="status" tab="执行状态">
              <BuildAiDiagnosis ref="diagRef" :build-id="detail.id" :status="detail.status" />
              <n-card size="small" title="工作流执行状态" style="margin-bottom:14px">
                <div class="status-flow" v-if="stepChips.length">
                  <template v-for="(c, i) in stepChips" :key="c.index ?? i">
                    <span
                      class="sf-chip clickable"
                      :class="'sf-' + c.status"
                      :title="`${c.name} · ${statusText[c.status] || c.status}（点击查看日志）`"
                      @click="jumpToStepLog(c.index ?? i)"
                    >{{ c.name }}</span>
                    <span v-if="i < stepChips.length - 1" class="sf-arrow">→</span>
                  </template>
                </div>
                <div
                  v-for="(s, i) in stepRows"
                  :key="s.index ?? i"
                  class="step-row clickable"
                  title="点击查看该步骤日志"
                  @click="jumpToStepLog(s.index ?? i)"
                >
                  <span class="kf-muted kf-num" style="width:22px">{{ i + 1 }}.</span>
                  <b style="width:210px">{{ s.name }}</b>
                  <n-tag size="tiny" :bordered="false">{{ s.kind }}</n-tag>
                  <n-tag size="small" :bordered="false" :type="statusType[s.status] || 'info'">{{ s.kind === 'approval' && detail.status === 'waiting_approval' ? '待审批' : (statusText[s.status] || s.status) }}</n-tag>
                  <span v-if="s.kind === 'approval'" class="kf-muted" style="font-size:11px;margin-left:6px">审批人：{{ approverText(s) }}</span>
                  <span v-if="s.meta?.if_expr" class="kf-muted kf-mono" style="font-size:11px;color:var(--kf-purple-ink)">if: {{ s.meta.if_expr }}</span>
                  <span v-if="s.meta?.retries" class="kf-muted" style="font-size:11px">重试×{{ s.meta.retries }}</span>
                  <span class="kf-muted kf-num" style="margin-left:auto">{{ (s.duration_ms / 1000).toFixed(1) }}s</span>
                </div>
              </n-card>

              <n-card size="small" title="制品">
                <KfTable :columns="artifactCols" :data="artifacts" empty="未收集到制品（可在流水线配置制品路径，如 target/*.jar）">
                  <template #cell-dl="{ row }">
                    <a href="#" style="color:var(--kf-primary)" @click.prevent="downloadWithTicket(`/api/artifacts/${row.id}/download`)">下载</a>
                  </template>
                </KfTable>
              </n-card>
            </n-tab-pane>

            <n-tab-pane name="logs">
              <template #tab>
                <span class="drawer-tab-label">
                  执行日志
                  <n-tag v-if="sseConnected" size="tiny" :bordered="false" type="success">实时</n-tag>
                  <span v-if="logs.length" class="kf-muted kf-num tab-count">{{ logs.length }}</span>
                </span>
              </template>

              <div class="tl-toolbar">
                <div class="kf-flex" style="gap:8px">
                  <n-input v-model:value="logSearch" size="small" clearable placeholder="搜索日志关键字（自动展开命中节点）" style="width:240px">
                    <template #prefix><Search :size="13" style="color:var(--kf-muted)" /></template>
                  </n-input>
                  <n-tag v-if="sseConnected" size="tiny" :bordered="false" type="success">SSE 已连接</n-tag>
                </div>
                <div class="kf-flex" style="gap:6px">
                  <n-button v-if="logTimelineNodes.length" size="small" @click="expandAllLogNodes(true)">
                    <template #icon><ChevronsUpDown :size="13" /></template>
                    展开全部
                  </n-button>
                  <n-button v-if="logTimelineNodes.length" size="small" @click="expandAllLogNodes(false)">
                    <template #icon><ChevronsDownUp :size="13" /></template>
                    折叠全部
                  </n-button>
                  <n-button size="small" @click="copyAllLogs">
                    <template #icon><Copy :size="13" /></template>
                    复制日志
                  </n-button>
                </div>
              </div>

              <div v-if="logTimelineNodes.length" class="tl-list">
                <div
                  v-for="(node, idx) in logTimelineNodes"
                  :id="'tl-node-' + node.key"
                  :key="node.key"
                  class="tl-item"
                  :class="['st-' + node.status, { open: isLogNodeOpen(node, idx), focused: focusedLogKey === node.key }]"
                >
                  <div class="tl-rail">
                    <span class="tl-dot kf-num">{{ idx + 1 }}</span>
                    <span v-if="idx < logTimelineNodes.length - 1" class="tl-line" />
                  </div>
                  <div class="tl-card">
                    <div class="tl-head" @click="toggleLogNode(node, idx)">
                      <div class="tl-head-left">
                        <ChevronDown v-if="isLogNodeOpen(node, idx)" :size="14" class="tl-chev" />
                        <ChevronRight v-else :size="14" class="tl-chev" />
                        <span class="tl-title">{{ node.title }}</span>
                        <n-tag size="tiny" :bordered="false">{{ kindLabel(node.kind) }}</n-tag>
                        <n-tag size="tiny" :bordered="false" :type="statusType[node.status] || 'info'">{{ statusText[node.status] || node.status }}</n-tag>
                      </div>
                      <div class="tl-head-right kf-num">
                        <span v-if="node.startTs" class="kf-mono kf-muted">{{ node.startTs }}</span>
                        <span class="kf-muted">{{ logSearch.trim() ? `${node.lines.length}/${node.totalLines} 行` : `${node.totalLines} 行` }}</span>
                        <span v-if="fmtStepMs(node.duration_ms)" class="tl-dur">{{ fmtStepMs(node.duration_ms) }}</span>
                      </div>
                    </div>
                    <div v-if="isLogNodeOpen(node, idx)" class="tl-body">
                      <template v-if="node.lines.length">
                        <div
                          v-for="(row, li) in node.lines"
                          :key="row.seq ?? li"
                          class="tl-log-row"
                          :class="{ 'is-err': row.stream === 'stderr', 'is-meta': row.line?.startsWith('[上下文]') || row.line?.startsWith('[执行命令]') }"
                        >
                          <span class="tl-ln">{{ li + 1 }}</span>
                          <span class="tl-ts">{{ toLocal(row.ts) }}</span>
                          <span class="tl-txt">{{ row.line }}</span>
                        </div>
                      </template>
                      <div v-else class="tl-empty-body">{{ logSearch.trim() ? '（无匹配日志）' : '（暂无日志输出）' }}</div>
                    </div>
                  </div>
                </div>
              </div>
              <div v-else class="kf-log tl-empty-box">（暂无日志输出）</div>
            </n-tab-pane>
          </n-tabs>
        </template>
      </n-drawer-content>
    </n-drawer>

    <n-modal v-model:show="showRetention" style="width:520px;max-width:94vw">
      <n-card title="构建与制品保留清理策略" :bordered="false" size="small" closable @close="showRetention = false">
        <n-spin :show="retentionLoading">
          <n-alert type="info" :bordered="false" style="margin-bottom:12px">
            当前库存：构建 <b>{{ retentionStats.total_builds }}</b> 条 · 制品 <b>{{ retentionStats.total_artifacts }}</b> 个（占用 <b>{{ fmtBytes(retentionStats.artifacts_bytes) }}</b>）。运行中构建与各环境最新成功部署的回滚目标会自动跳过保护。
          </n-alert>
          <n-form label-width="150" size="small">
            <n-form-item label="启用每小时自动清理">
              <n-switch v-model:value="retentionForm.enabled" :disabled="!isAdmin" />
            </n-form-item>
            <n-form-item label="构建记录保留天数">
              <n-input-number v-model:value="retentionForm.build_retention_days" :disabled="!isAdmin" :min="1" :max="365" style="width:160px" />
            </n-form-item>
            <n-form-item label="单工作流保留上限">
              <n-input-number v-model:value="retentionForm.max_builds_per_pipeline" :disabled="!isAdmin" :min="10" :max="5000" :step="10" style="width:160px" />
            </n-form-item>
            <n-form-item label="制品文件保留天数">
              <n-input-number v-model:value="retentionForm.artifact_retention_days" :disabled="!isAdmin" :min="1" :max="365" style="width:160px" />
            </n-form-item>
          </n-form>
          <div v-if="retentionForm.last_run_at" class="kf-muted" style="font-size:11.5px;margin-top:4px">
            上次清理：{{ toLocal(retentionForm.last_run_at) }} · {{ retentionForm.last_summary }}
          </div>
          <n-alert v-if="retentionReport" :type="retentionReport.dry_run ? 'warning' : 'success'" :bordered="false" style="margin-top:10px">
            <b>{{ retentionReport.dry_run ? '预览结果（未实际删除）：' : '清理完成：' }}</b>
            构建 {{ retentionReport.deleted_builds }} 条 · 日志 {{ retentionReport.deleted_logs }} 行 · 制品 {{ retentionReport.deleted_artifacts }} 个 · 批次 {{ retentionReport.deleted_runs }} 条 · 预计/释放 {{ fmtBytes(retentionReport.freed_bytes) }}
          </n-alert>
        </n-spin>
        <template #footer>
          <div class="kf-flex" style="justify-content:space-between;flex-wrap:wrap;gap:8px">
            <div v-if="isAdmin" class="kf-flex" style="gap:6px">
              <n-button size="small" :loading="retentionRunning" @click="runRetentionCleanup(true)">预览可清理项</n-button>
              <n-button size="small" type="error" secondary :loading="retentionRunning" @click="runRetentionCleanup(false)">立即清理</n-button>
            </div>
            <span v-else class="kf-muted" style="font-size:11.5px">仅管理员可修改或执行清理</span>
            <div class="kf-flex" style="gap:6px">
              <n-button size="small" @click="showRetention = false">关闭</n-button>
              <n-button v-if="isAdmin" size="small" type="primary" :loading="retentionSaving" @click="saveRetentionPolicy">保存策略</n-button>
            </div>
          </div>
        </template>
      </n-card>
    </n-modal>

    <ApprovalDecisionModal
      v-model:show="approvalModal.show"
      :mode="approvalModal.mode"
      kind="workflow"
      :title="approvalModal.stepName"
      :subtitle="detail?.pipeline_name || ''"
      :meta="[
        { label: '项目', value: detail?.project_name || '' },
        { label: '分支', value: detail?.branch || '' },
        { label: '构建', value: detail?.id ? `#${detail.id.slice(0, 8)}` : '' },
        { label: '触发人', value: detail?.trigger_by || '' }
      ]"
      :loading="approvalModal.loading"
      @confirm="confirmBuildApproval"
    />

    <n-modal v-model:show="showDep" style="width:440px">
      <n-card title="部署构建" :bordered="false" size="small">
        <n-select v-model:value="depEnvId" :options="envList.map(e => ({ label: `${e.project_name} · ${e.name} (${e.env_type})`, value: e.id }))" placeholder="选择目标环境" />
        <template #footer><div class="kf-flex" style="justify-content:flex-end">
          <n-button size="small" @click="showDep = false">取消</n-button><n-button size="small" type="primary" @click="doDeploy">开始部署</n-button>
        </div></template>
      </n-card>
    </n-modal>
  </div>
</template>

<style scoped>
.bt-wrap { overflow-x: auto; }
.bt-table { width: 100%; border-collapse: collapse; font-size: 12.5px; }
.bt-table thead th {
  text-align: left;
  font-weight: 600;
  font-size: 12px;
  color: var(--kf-muted);
  background: var(--kf-surface-soft);
  padding: 9px 12px;
  border-bottom: 1px solid var(--kf-border);
  white-space: nowrap;
}
.bt-row td {
  padding: 9px 12px;
  border-bottom: 1px solid var(--kf-border);
  color: var(--kf-ink);
  white-space: nowrap;
}
.bt-row { cursor: pointer; transition: background-color 0.1s ease; }
.bt-row:hover td { background: var(--kf-surface-soft); }
.bt-row.bt-sub td { background: color-mix(in srgb, var(--kf-surface-soft) 55%, var(--kf-surface)); font-size: 12px; }
.bt-row.bt-sub:hover td { background: var(--kf-surface-soft); }
.bt-expand { display: inline-flex; align-items: center; gap: 5px; }
.bt-name-cell { display: flex; align-items: center; gap: 10px; }
.bt-job-dots { display: inline-flex; align-items: center; gap: 4px; padding: 1px 7px; border-radius: 999px; background: var(--kf-surface-soft); border: 1px solid var(--kf-border); }
.bt-sub-indent { padding-left: 32px !important; color: var(--kf-muted); }
.bt-sub-name { color: var(--kf-ink-2); font-weight: 500; }
.bt-empty { text-align: center; padding: 36px 12px; color: var(--kf-muted); }
.bt-pager { display: flex; justify-content: flex-end; align-items: center; gap: 10px; padding: 10px 14px; border-top: 1px solid var(--kf-border); }

.drawer-tabs { margin-top: 2px; }
.drawer-tab-label { display: inline-flex; align-items: center; gap: 6px; }
.tab-count { font-size: 11px; }

.step-row { display: flex; align-items: center; gap: 8px; flex-wrap: wrap; padding: 6px 6px; border-bottom: 1px dashed var(--kf-border); font-size: 12.5px; border-radius: 4px; transition: background-color 0.12s ease; }
.step-row:last-child { border-bottom: none; }
.step-row.clickable { cursor: pointer; }
.step-row.clickable:hover { background: var(--kf-surface-soft); }

.status-flow { display: flex; flex-wrap: wrap; align-items: center; gap: 5px; margin-bottom: 10px; padding-bottom: 10px; border-bottom: 1px dashed var(--kf-border); }
.sf-chip { font-size: 11px; padding: 2px 8px; border-radius: 999px; border: 1px solid var(--kf-border); background: var(--kf-surface-soft); color: var(--kf-ink-2); max-width: 140px; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; transition: filter 0.12s ease, border-color 0.12s ease; }
.sf-chip.clickable { cursor: pointer; }
.sf-chip.clickable:hover { border-color: var(--kf-primary); filter: brightness(0.97); }
.sf-arrow { color: var(--kf-muted); font-size: 11px; }
.sf-succeeded { background: var(--kf-success-bg); border-color: var(--kf-success-border); color: var(--kf-success-ink); }
.sf-failed { background: var(--kf-danger-bg); border-color: var(--kf-danger-border); color: var(--kf-danger-ink); }
.sf-running { background: var(--kf-info-bg); border-color: var(--kf-info-border); color: var(--kf-info-ink); font-weight: 600; }
.sf-warning, .sf-waiting_approval { background: var(--kf-warn-bg); border-color: var(--kf-warn-border); color: var(--kf-warn-ink); font-weight: 600; }
.sf-pending { background: var(--kf-surface-soft); border-color: var(--kf-border); color: var(--kf-muted); }

.tl-toolbar { display: flex; align-items: center; justify-content: space-between; flex-wrap: wrap; gap: 8px; margin-bottom: 12px; }
.tl-list { display: flex; flex-direction: column; }
.tl-item { display: flex; gap: 12px; align-items: stretch; }
.tl-rail { display: flex; flex-direction: column; align-items: center; flex-shrink: 0; width: 22px; }
.tl-dot {
  width: 22px;
  height: 22px;
  border-radius: 50%;
  display: inline-flex;
  align-items: center;
  justify-content: center;
  font-size: 11px;
  font-weight: 600;
  color: var(--kf-muted);
  background: var(--kf-surface);
  border: 1.5px solid var(--kf-border-strong);
  margin-top: 9px;
  flex-shrink: 0;
}
.tl-item.st-succeeded .tl-dot { color: #fff; background: #16a34a; border-color: #16a34a; }
.tl-item.st-failed .tl-dot { color: #fff; background: #ef4444; border-color: #ef4444; }
.tl-item.st-running .tl-dot { color: var(--kf-primary); background: var(--kf-surface); border-color: var(--kf-primary); box-shadow: 0 0 0 3px var(--kf-primary-soft); }
.tl-item.st-warning .tl-dot,
.tl-item.st-waiting_approval .tl-dot { color: #fff; background: #f59e0b; border-color: #f59e0b; }
.tl-item.st-skipped .tl-dot,
.tl-item.st-canceled .tl-dot { opacity: 0.6; }
.tl-line { flex: 1; width: 1.5px; background: var(--kf-border-strong); margin: 4px 0 -9px; min-height: 12px; }

.tl-card {
  flex: 1;
  min-width: 0;
  margin-bottom: 10px;
  border: 1px solid var(--kf-border);
  border-radius: var(--kf-radius-sm);
  background: var(--kf-surface);
  overflow: hidden;
  transition: border-color 0.14s ease, box-shadow 0.14s ease;
}
.tl-item.open .tl-card { border-color: var(--kf-border-strong); }
.tl-item.focused .tl-card { border-color: var(--kf-primary); box-shadow: 0 0 0 2px var(--kf-primary-soft); }
.tl-head {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 10px;
  padding: 9px 12px;
  cursor: pointer;
  user-select: none;
  background: var(--kf-surface);
  transition: background-color 0.12s ease;
}
.tl-head:hover { background: var(--kf-surface-soft); }
.tl-head-left { display: flex; align-items: center; gap: 7px; min-width: 0; flex-wrap: wrap; }
.tl-chev { color: var(--kf-muted); flex-shrink: 0; }
.tl-title { font-size: 13px; font-weight: 600; color: var(--kf-ink); overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
.tl-head-right { display: flex; align-items: center; gap: 10px; font-size: 11.5px; flex-shrink: 0; }
.tl-dur { color: var(--kf-ink-2); font-weight: 500; }

.tl-body {
  background: var(--kf-term-bg);
  border-top: 1px solid var(--kf-term-border);
  padding: 8px 10px;
  max-height: 400px;
  overflow: auto;
  font-family: 'JetBrains Mono', Menlo, monospace;
  font-size: 12px;
  line-height: 1.6;
}
.tl-log-row { display: flex; gap: 10px; color: var(--kf-term-ink); padding: 0 4px; border-radius: 3px; }
.tl-log-row.is-err { color: #fda4af; background: rgba(225, 29, 72, 0.14); }
.tl-log-row.is-meta { color: #93c5fd; }
.tl-ln { width: 28px; text-align: right; color: var(--kf-term-muted); opacity: 0.7; user-select: none; flex-shrink: 0; }
.tl-ts { color: var(--kf-term-muted); user-select: none; flex-shrink: 0; white-space: nowrap; }
.tl-txt { white-space: pre-wrap; word-break: break-all; }
.tl-empty-body { color: var(--kf-term-muted); padding: 6px 8px; }
.tl-empty-box { color: var(--kf-term-muted); padding: 14px; }
</style>
