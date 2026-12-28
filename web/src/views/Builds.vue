<script setup lang="ts">
import { computed, onMounted, onUnmounted, ref, watch } from 'vue'
import { useRoute } from 'vue-router'
import { useMessage } from 'naive-ui'
import KfTable from '@/components/KfTable.vue'
import { api, errMsg, tokenQuery } from '@/api'
import { toLocal, timeAgo } from '@/time'
import { session } from '@/store'

const route = useRoute()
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
const page = ref(1)
const pageSize = ref(20)
watch([searchKw, filterProject, filterBranch], () => {
  localStorage.setItem('kf_builds_search', searchKw.value)
  localStorage.setItem('kf_builds_project', filterProject.value || '')
  localStorage.setItem('kf_builds_branch', filterBranch.value || '')
})
watch([searchKw, filterProject, filterBranch, filterStatus, pageSize], () => { page.value = 1 })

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
const columns = [
  { title: '构建', key: 'shortId', width: 90 },
  { title: '项目', key: 'project_name', width: 140 },
  { title: '流水线', key: 'pipeline_name' },
  { title: '分支', key: 'branch', width: 110 },
  { title: '状态', key: 'status', width: 90 },
  { title: '耗时', key: 'duration', width: 80 },
  { title: '触发人', key: 'trigger_by', width: 160 },
  { title: '开始时间', key: 'started_at', width: 180 }
]
const projectOptions = computed(() => [...new Set(builds.value.map(b => b.project_name).filter(Boolean))].map(v => ({ label: v, value: v })))
const branchOptions = computed(() => [...new Set(builds.value.map(b => b.branch).filter(Boolean))].map(v => ({ label: v, value: v })))
function buildDuration(b: any) {
  if (!b.finished_at || !b.started_at) return b.status === 'running' ? '进行中' : '—'
  const ms = new Date(b.finished_at.replace(' ', 'T') + 'Z').getTime() - new Date(b.started_at.replace(' ', 'T') + 'Z').getTime()
  return isNaN(ms) ? '—' : `${Math.max(0.1, ms / 1000).toFixed(1)}s`
}
const displayRows = computed(() => builds.value
  .filter(b => (!filterProject.value || b.project_name === filterProject.value))
  .filter(b => (!filterBranch.value || b.branch === filterBranch.value))
  .filter(b => {
    if (!searchKw.value.trim()) return true
    const kw = searchKw.value.trim().toLowerCase()
    return [b.id, b.project_name, b.pipeline_name, b.branch, b.commit_sha, b.trigger_by].some(v => String(v || '').toLowerCase().includes(kw))
  })
  .map(b => ({
    ...b,
    shortId: b.id.slice(0, 8),
    pipeline_name: (b.pipeline_name || '已删除的流水线') + (b.job_name ? ' · ' + b.job_name : ''),
    project_name: b.project_name || '已删除项目',
    duration: buildDuration(b)
  })))
const pagedRows = computed(() => {
  const start = (page.value - 1) * pageSize.value
  return displayRows.value.slice(start, start + pageSize.value)
})
const totalPages = computed(() => Math.max(1, Math.ceil(displayRows.value.length / pageSize.value)))
watch(totalPages, tp => { if (page.value > tp) page.value = tp })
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
      <div><h1 class="kf-title">构建记录</h1><div class="kf-sub">SSE 实时日志 · 取消 / 全部重跑 / 从失败步骤重跑 · 一键部署</div></div>
      <div class="kf-flex">
        <n-input v-model:value="searchKw" clearable placeholder="搜索构建/项目/流水线/分支/触发人" size="small" style="width:230px" />
        <n-select v-model:value="filterProject" :options="projectOptions" clearable placeholder="全部项目" size="small" style="width:130px" />
        <n-select v-model:value="filterBranch" :options="branchOptions" clearable placeholder="全部分支" size="small" style="width:110px" />
        <n-select v-model:value="filterStatus" :options="statusOptions" clearable placeholder="全部状态" size="small" style="width:130px" @update:value="load" />
        <n-button size="small" @click="load">刷新</n-button>
      </div>
    </div>

    <n-card size="small">
      <KfTable :columns="columns" :data="pagedRows" clickable empty="没有匹配的构建记录" @row-click="openBuild">
        <template #cell-pipeline_name="{ row }"><span :class="{ 'kf-muted': row.pipeline_name === '已删除的流水线' }">{{ row.pipeline_name }}</span></template>
        <template #cell-status="{ row }">
          <n-tag size="small" :bordered="false" :type="statusType[row.status] || 'info'">{{ statusText[row.status] || row.status }}</n-tag>
        </template>
        <template #cell-started_at="{ row }">
          <span :title="timeAgo(row.started_at)">{{ toLocal(row.started_at) }}</span>
        </template>
      </KfTable>
      <div v-if="displayRows.length" class="kf-flex" style="justify-content:flex-end;align-items:center;gap:10px;margin-top:12px">
        <span class="kf-muted" style="font-size:12px">共 {{ displayRows.length }} 条</span>
        <n-pagination v-model:page="page" v-model:page-size="pageSize" :item-count="displayRows.length" :page-sizes="[20, 50, 100]" show-size-picker />
      </div>
    </n-card>

    <n-drawer :show="showDrawer" :width="820" placement="right" @update:show="(v: boolean) => { showDrawer = v; if (!v) closeStream() }">
      <n-drawer-content :title="detail ? `${detail.pipeline_name || ''} · ${detail.id.slice(0, 8)}` : '构建详情'" closable>
        <template v-if="detail">
          <div class="kf-flex" style="margin-bottom:14px">
            <n-tag size="small" :bordered="false" :type="statusType[detail.status] || 'info'">{{ statusText[detail.status] || detail.status }}</n-tag>
            <span class="kf-muted">{{ detail.branch }} @ {{ detail.commit_sha || '本地' }} · {{ detail.trigger_by }}</span>
            <n-button v-if="activeStatuses.includes(detail.status)" size="small" type="warning" @click="cancel(detail)">取消构建</n-button>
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
            <div style="font-size:12px;color:#92400e;margin-top:6px">{{ canApproveAny ? '审批通过后工作流将继续执行后续节点；审批人为节点指定成员或团队管理员。' : '当前账号不在该节点的审批人名单内，仅可查看进度。' }}</div>
          </n-alert>

          <n-card size="small" title="工作流执行状态" style="margin-bottom:14px">
            <div class="status-flow" v-if="stepChips.length">
              <template v-for="(c, i) in stepChips" :key="i">
                <span class="sf-chip" :class="'sf-' + c.status" :title="`${c.name} · ${statusText[c.status] || c.status}`">{{ c.name }}</span>
                <span v-if="i < stepChips.length - 1" class="sf-arrow">→</span>
              </template>
            </div>
            <div v-for="(s, i) in stepRows" :key="i" class="kf-flex" style="padding:6px 0;border-bottom:1px dashed #f1f5f9">
              <span class="kf-muted" style="width:22px">{{ i + 1 }}.</span>
              <b style="width:210px">{{ s.name }}</b>
              <n-tag size="tiny" :bordered="false">{{ s.kind }}</n-tag>
              <n-tag size="small" :bordered="false" :type="statusType[s.status] || 'info'">{{ s.kind === 'approval' && detail.status === 'waiting_approval' ? '待审批' : (statusText[s.status] || s.status) }}</n-tag>
              <span v-if="s.kind === 'approval'" class="kf-muted" style="font-size:11px;margin-left:6px">审批人：{{ approverText(s) }}</span>
              <span v-if="s.meta?.if_expr" class="kf-muted kf-mono" style="font-size:11px;color:#7c3aed">if: {{ s.meta.if_expr }}</span>
              <span v-if="s.meta?.retries" class="kf-muted" style="font-size:11px">重试×{{ s.meta.retries }}</span>
              <span class="kf-muted" style="margin-left:auto">{{ (s.duration_ms / 1000).toFixed(1) }}s</span>
            </div>
          </n-card>

          <n-card size="small" style="margin-bottom:14px">
            <template #header><div class="kf-flex"><b>实时日志</b><n-tag v-if="es" size="tiny" :bordered="false" type="success">SSE 已连接</n-tag></div></template>
            <div class="kf-log" style="max-height:420px">
              <div v-for="l in logs" :key="l.seq" :class="{ err: l.stream === 'stderr' }">{{ toLocal(l.ts) }} {{ l.line }}</div>
              <div v-if="!logs.length" style="color:#6b7280">（暂无日志输出）</div>
            </div>
          </n-card>

          <n-card size="small" title="制品">
            <KfTable :columns="artifactCols" :data="artifacts" empty="未收集到制品（可在流水线配置制品路径，如 target/*.jar）">
              <template #cell-dl="{ row }">
                <a :href="`/api/artifacts/${row.id}/download?token=${tokenQuery()}`" style="color:#2563eb">下载</a>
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
.status-flow { display: flex; flex-wrap: wrap; align-items: center; gap: 4px; margin-bottom: 10px; padding-bottom: 10px; border-bottom: 1px dashed #e2e8f0; }
.sf-chip { font-size: 11px; padding: 2px 8px; border-radius: 10px; border: 1px solid #cbd5e1; background: #f8fafc; color: #475569; max-width: 130px; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
.sf-arrow { color: #94a3b8; font-size: 11px; }
.sf-succeeded { background: #f0fdf4; border-color: #86efac; color: #15803d; }
.sf-failed { background: #fef2f2; border-color: #fca5a5; color: #b91c1c; }
.sf-running { background: #eff6ff; border-color: #93c5fd; color: #1d4ed8; font-weight: 600; }
.sf-warning { background: #fffbeb; border-color: #fcd34d; color: #b45309; }
.sf-waiting_approval { background: #fff7ed; border-color: #fdba74; color: #c2410c; font-weight: 600; }
.sf-pending { background: #f8fafc; border-color: #e2e8f0; color: #94a3b8; }
</style>
