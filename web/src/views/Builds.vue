<script setup lang="ts">
import { computed, onMounted, onUnmounted, ref, watch } from 'vue'
import { useRoute, useRouter } from 'vue-router'
import { useMessage } from 'naive-ui'
import { ChevronRight, ChevronDown, RefreshCw, Search, ExternalLink } from 'lucide-vue-next'
import KfTable from '@/components/KfTable.vue'
import { api, errMsg, tokenQuery } from '@/api'
import { toLocal, timeAgo } from '@/time'
import { session } from '@/store'

const route = useRoute()
const router = useRouter()
const message = useMessage()
const builds = ref<any[]>([])
const filterStatus = ref<string | null>(null)
const showDrawer = ref(false)
const detail = ref<any>(null)
const logs = ref<any[]>([])
const artifacts = ref<any[]>([])
const selectedId = ref('')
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
  return `${(ms / 1000).toFixed(1)}s`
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

async function decideStep(stepIndex: number, approve: boolean) {
  if (!detail.value) return
  try {
    await api.post(`/builds/${detail.value.id}/approval`, { step_index: stepIndex, approve })
    message.success(approve ? '已批准，继续执行后续节点' : '已拒绝该节点')
    await loadDetail(detail.value.id)
  } catch (e) { message.error(errMsg(e)) }
}

async function load() {
  builds.value = await api.get('/builds', { limit: 5000, ...(filterStatus.value ? { status: filterStatus.value } : {}) })
}
async function loadDetail(id: string) {
  const r = await api.get(`/builds/${id}`)
  detail.value = r.build; logs.value = r.logs; artifacts.value = r.artifacts.map((a: any) => ({ ...a, shortSha: a.sha256.slice(0, 12) + '…' }))
}
function closeStream() { if (es) { es.close(); es = null } }
function openStream(id: string) {
  closeStream()
  es = new EventSource(`/api/builds/${id}/logs/stream?token=${tokenQuery()}`)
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
function openBuild(row: any) {
  selectedId.value = row.id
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
      <div class="kf-flex" style="gap:10px">
        <n-button-group size="small">
          <n-button :type="groupByRun ? 'primary' : 'default'" @click="groupByRun = true">按批次聚合</n-button>
          <n-button :type="!groupByRun ? 'primary' : 'default'" @click="groupByRun = false">全部任务明细</n-button>
        </n-button-group>
        <span class="kf-muted kf-num">共 {{ groupedEntries.length }} 条</span>
      </div>
      <div class="kf-flex">
        <n-input v-model:value="searchKw" clearable placeholder="搜索构建 ID / 项目 / 分支 / 触发人" size="small" style="width:270px">
          <template #prefix><Search :size="13" style="color:var(--kf-muted)" /></template>
        </n-input>
        <n-select v-model:value="filterProject" :options="projectOptions" clearable placeholder="全部项目" size="small" style="width:128px" />
        <n-select v-model:value="filterBranch" :options="branchOptions" clearable placeholder="全部分支" size="small" style="width:110px" />
        <n-select v-model:value="filterStatus" :options="statusOptions" clearable placeholder="全部状态" size="small" style="width:116px" @update:value="load" />
        <n-button size="small" @click="load">
          <template #icon><RefreshCw :size="13" /></template>
          刷新
        </n-button>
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
              <th style="width:80px">耗时</th>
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
                  <td style="text-align:right"><n-button size="tiny" text type="primary" @click.stop="openBuild(jb)">日志</n-button></td>
                </tr>
              </template>
              <tr v-else-if="!entry.isGroup" class="bt-row" @click="openBuild(entry.build)">
                <td class="kf-mono">{{ entry.build.shortId }}</td>
                <td>{{ entry.build.project_name }}</td>
                <td :class="{ 'kf-muted': entry.build.pipeline_name === '已删除的流水线' }">{{ entry.build.displayName }}</td>
                <td class="kf-mono">{{ entry.build.branch || '—' }}</td>
                <td><n-tag size="tiny" :bordered="false" :type="statusType[entry.build.status] || 'info'">{{ statusText[entry.build.status] || entry.build.status }}</n-tag></td>
                <td class="kf-num kf-muted">{{ entry.build.duration }}</td>
                <td class="kf-muted">{{ entry.build.trigger_by }}</td>
                <td class="kf-num kf-muted" :title="timeAgo(entry.build.started_at)">{{ toLocal(entry.build.started_at) }}</td>
                <td style="text-align:right"><n-button size="tiny" text type="primary" @click.stop="openBuild(entry.build)">详情</n-button></td>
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
            <n-button v-if="activeStatuses.includes(detail.status)" size="small" type="warning" secondary @click="cancel(detail)">取消构建</n-button>
            <n-button size="small" @click="retry(detail.id, false)">全部重跑</n-button>
            <n-button size="small" :disabled="!detail.steps_state?.some((s: any) => s.status === 'failed')" @click="retry(detail.id, true)">从失败步骤重跑</n-button>
            <n-button v-if="detail.status === 'succeeded'" size="small" type="primary" @click="openDeploy(detail)">部署此构建</n-button>
          </div>

          <n-alert v-if="pendingApprovalSteps.length" type="warning" title="工作流已暂停，等待人工审批" style="margin-bottom:14px">
            <div v-for="s in pendingApprovalSteps" :key="s.index" class="kf-flex" style="margin-top:8px;justify-content:space-between">
              <span>审批节点：<b>{{ s.name }}</b>（第 {{ Number(s.index) + 1 }} 步）· 审批人：<b>{{ approverText(s) }}</b></span>
              <div class="kf-flex">
                <n-button size="small" type="success" :disabled="!canApproveStep(s)" @click="decideStep(Number(s.index), true)">批准通过</n-button>
                <n-button size="small" type="error" :disabled="!canApproveStep(s)" @click="decideStep(Number(s.index), false)">拒绝</n-button>
              </div>
            </div>
            <div style="font-size:12px;color:var(--kf-warn-ink);margin-top:6px">{{ canApproveAny ? '审批通过后工作流将继续执行后续节点；审批人为节点指定成员或团队管理员。' : '当前账号不在该节点的审批人名单内，仅可查看进度。' }}</div>
          </n-alert>

          <n-card size="small" title="工作流执行状态" style="margin-bottom:14px">
            <div class="status-flow" v-if="stepChips.length">
              <template v-for="(c, i) in stepChips" :key="i">
                <span class="sf-chip" :class="'sf-' + c.status" :title="`${c.name} · ${statusText[c.status] || c.status}`">{{ c.name }}</span>
                <span v-if="i < stepChips.length - 1" class="sf-arrow">→</span>
              </template>
            </div>
            <div v-for="(s, i) in stepRows" :key="i" class="step-row">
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

          <n-card size="small" style="margin-bottom:14px">
            <template #header><div class="kf-flex"><b>实时日志</b><n-tag v-if="es" size="tiny" :bordered="false" type="success">SSE 已连接</n-tag></div></template>
            <div class="kf-log" style="max-height:420px">
              <div v-for="l in logs" :key="l.seq" :class="{ err: l.stream === 'stderr' }">{{ toLocal(l.ts) }} {{ l.line }}</div>
              <div v-if="!logs.length" style="color:#94a3b8">（暂无日志输出）</div>
            </div>
          </n-card>

          <n-card size="small" title="制品">
            <KfTable :columns="artifactCols" :data="artifacts" empty="未收集到制品（可在流水线配置制品路径，如 target/*.jar）">
              <template #cell-dl="{ row }">
                <a :href="`/api/artifacts/${row.id}/download?token=${tokenQuery()}`" style="color:var(--kf-primary)">下载</a>
              </template>
            </KfTable>
          </n-card>
        </template>
      </n-drawer-content>
    </n-drawer>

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

.step-row { display: flex; align-items: center; gap: 8px; flex-wrap: wrap; padding: 6px 0; border-bottom: 1px dashed var(--kf-border); font-size: 12.5px; }
.step-row:last-child { border-bottom: none; }

.status-flow { display: flex; flex-wrap: wrap; align-items: center; gap: 5px; margin-bottom: 10px; padding-bottom: 10px; border-bottom: 1px dashed var(--kf-border); }
.sf-chip { font-size: 11px; padding: 2px 8px; border-radius: 999px; border: 1px solid var(--kf-border); background: var(--kf-surface-soft); color: var(--kf-ink-2); max-width: 140px; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
.sf-arrow { color: var(--kf-muted); font-size: 11px; }
.sf-succeeded { background: var(--kf-success-bg); border-color: var(--kf-success-border); color: var(--kf-success-ink); }
.sf-failed { background: var(--kf-danger-bg); border-color: var(--kf-danger-border); color: var(--kf-danger-ink); }
.sf-running { background: var(--kf-info-bg); border-color: var(--kf-info-border); color: var(--kf-info-ink); font-weight: 600; }
.sf-warning, .sf-waiting_approval { background: var(--kf-warn-bg); border-color: var(--kf-warn-border); color: var(--kf-warn-ink); font-weight: 600; }
.sf-pending { background: var(--kf-surface-soft); border-color: var(--kf-border); color: var(--kf-muted); }
</style>
