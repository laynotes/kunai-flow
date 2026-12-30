<script setup lang="ts">
import { computed, onMounted, onUnmounted, ref, watch } from 'vue'
import { useRoute, useRouter } from 'vue-router'
import { useDialog, useMessage } from 'naive-ui'
import {
  Check,
  X,
  RefreshCw,
  Bell,
  ArrowUpRight,
  Clock,
  ShieldCheck,
  Package,
  FileArchive,
  GitBranch,
  Terminal,
  ChevronDown,
  ChevronRight,
  Search
} from 'lucide-vue-next'
import { api, downloadWithTicket, errMsg } from '@/api'
import { confirmDialog } from '@/confirm'
import { toLocal } from '@/time'

interface ApprovalItem {
  id: string
  kind: 'workflow' | 'deployment'
  status: 'pending' | 'approved' | 'rejected' | 'expired' | 'canceled' | string
  title: string
  build_id: string
  step_index: number
  step_name: string
  build_status: string
  run_id: string
  pipeline_id: string
  pipeline_name: string
  project_id: string
  project_name: string
  job_name: string
  branch: string
  commit_sha: string
  trigger_by: string
  approvers: string[]
  can_approve: boolean
  timeout_secs: number
  created_at: string
  decided_at: string | null
  approver: string | null
  comment: string
  deployment_id: string
  environment_id: string
  env_name: string
  env_type: string
  strategy: string
}

const route = useRoute()
const router = useRouter()
const message = useMessage()
const dialog = useDialog()

const scope = ref<'mine' | 'pending' | 'history'>('mine')
const scopeInitialized = ref(false)
const kindFilter = ref<'all' | 'workflow' | 'deployment'>('all')
const projectFilter = ref<string | null>(null)
const decisionFilter = ref<string | null>(null)
const keyword = ref('')

const loading = ref(false)
const detailLoading = ref(false)
const submitting = ref(false)
const commentText = ref('')
const logsOpen = ref(false)

const items = ref<ApprovalItem[]>([])
const counts = ref({ mine: 0, pending: 0, workflow_pending: 0, deployment_pending: 0, history: 0 })
const projects = ref<Array<{ id: string; name: string }>>([])
const selectedId = ref('')
const detail = ref<any>(null)
const nowMs = ref(Date.now())

let listTimer: number | undefined
let tickTimer: number | undefined

const statusMeta: Record<string, { label: string; type: 'warning' | 'success' | 'error' | 'info' | 'default' }> = {
  pending: { label: '待审批', type: 'warning' },
  approved: { label: '已通过', type: 'success' },
  rejected: { label: '已拒绝', type: 'error' },
  expired: { label: '已超时', type: 'error' },
  canceled: { label: '已取消', type: 'default' }
}

const jobStatusLabel: Record<string, { label: string; type: 'warning' | 'success' | 'error' | 'info' | 'primary' }> = {
  queued: { label: '排队中', type: 'info' },
  running: { label: '运行中', type: 'primary' },
  waiting_approval: { label: '待审批', type: 'warning' },
  succeeded: { label: '成功', type: 'success' },
  warning: { label: '警告', type: 'warning' },
  failed: { label: '失败', type: 'error' },
  canceled: { label: '已取消', type: 'warning' },
  skipped: { label: '已跳过', type: 'info' }
}

const strategyLabel: Record<string, string> = {
  rolling: '滚动发布',
  rollback: '手动回滚',
  auto_rollback: '自动回滚'
}

const kindOptions = [
  { label: '全部类型', value: 'all' },
  { label: '工作流节点', value: 'workflow' },
  { label: '环境部署', value: 'deployment' }
]
const decisionOptions = [
  { label: '已通过', value: 'approved' },
  { label: '已拒绝', value: 'rejected' },
  { label: '已超时', value: 'expired' },
  { label: '已取消', value: 'canceled' }
]
const projectOptions = computed(() => projects.value.map(p => ({ label: p.name, value: p.id })))

const selectedItem = computed(() => items.value.find(i => i.id === selectedId.value) || detail.value?.item || null)

const quickChips = [
  { label: '同意放行', text: '已核对构建产物，同意放行', reject: false },
  { label: '验证通过', text: '验证通过，准予发布', reject: false },
  { label: '暂缓发布', text: '暂缓发布，待补充验证或变更窗口', reject: true }
]

function primaryTitle(it: ApprovalItem): string {
  if (it.kind === 'deployment') {
    const env = it.env_name || it.step_name || '目标环境'
    return it.env_type ? `部署至 ${env} (${it.env_type})` : `部署至 ${env}`
  }
  return it.step_name || it.title || '人工审批'
}

function crumbParts(it: ApprovalItem): string[] {
  const parts: string[] = []
  if (it.project_name) parts.push(it.project_name)
  if (it.kind === 'workflow') {
    if (it.pipeline_name) parts.push(it.pipeline_name)
    if (it.job_name && it.job_name !== it.pipeline_name) parts.push(it.job_name)
  } else if (it.pipeline_name) {
    parts.push(it.pipeline_name)
  }
  return parts
}

function crumbLine(it: ApprovalItem): string {
  return crumbParts(it).join(' · ') || (it.kind === 'deployment' ? '环境部署' : '工作流')
}

function parseUtcMs(ts?: string | null): number {
  if (!ts) return NaN
  const normalized = ts.includes('T') ? ts : ts.replace(' ', 'T')
  const withZ = /Z|[+-]\d\d:\d\d$/.test(normalized) ? normalized : `${normalized}Z`
  return new Date(withZ).getTime()
}

function fmtDuration(sec: number): string {
  const s = Math.max(0, Math.floor(sec))
  if (s < 60) return `${s}秒`
  const m = Math.floor(s / 60)
  if (m < 60) return `${m}分钟`
  const h = Math.floor(m / 60)
  const rm = m % 60
  if (h < 24) return rm ? `${h}小时${rm}分` : `${h}小时`
  const d = Math.floor(h / 24)
  const rh = h % 24
  return rh ? `${d}天${rh}小时` : `${d}天`
}

function shortLocal(ts?: string | null): string {
  if (!ts) return '—'
  const full = toLocal(ts)
  // YYYY-MM-DD HH:MM:SS -> MM-DD HH:MM
  const m = full.match(/^\d{4}-(\d{2}-\d{2}\s+\d{2}:\d{2})/)
  return m ? m[1] : full
}

function waitSummary(it: ApprovalItem): string {
  const start = parseUtcMs(it.created_at)
  if (isNaN(start)) return ''
  const waited = Math.max(0, (nowMs.value - start) / 1000)
  if (it.status !== 'pending') return shortLocal(it.decided_at || it.created_at)
  let text = `已等 ${fmtDuration(waited)}`
  if (it.timeout_secs > 0) {
    const remain = it.timeout_secs - waited
    text += remain > 0 ? `（剩余 ${fmtDuration(remain)}）` : '（即将超时）'
  }
  return text
}

function rowRightTime(it: ApprovalItem): string {
  if (it.status !== 'pending') return shortLocal(it.decided_at || it.created_at)
  const start = parseUtcMs(it.created_at)
  if (isNaN(start)) return ''
  return `已等 ${fmtDuration(Math.max(0, (nowMs.value - start) / 1000))}`
}

function formatApprovers(list: string[] | undefined): string {
  if (!list || !list.length) return '任意管理员'
  return list.map(a => a.startsWith('role:') ? `角色 ${a.slice(5)}` : a).join('、')
}

const paramEntries = computed(() => {
  const p = detail.value?.params
  if (!p || typeof p !== 'object') return []
  return Object.entries(p).filter(([, v]) => v !== '' && v !== null && v !== undefined)
})

function envMetaTags(cfg: any): string[] {
  if (!cfg) return []
  const out: string[] = []
  if (cfg.target_server) out.push(`目标机 ${cfg.target_server}`)
  if (cfg.base_url) out.push(`健康探测 ${cfg.base_url}`)
  if (Array.isArray(cfg.services) && cfg.services.length) out.push(`服务 ${cfg.services.join(', ')}`)
  if (cfg.auto_rollback) out.push('自动回滚')
  if (Number(cfg.observe_secs) > 0) out.push(`观察 ${cfg.observe_secs}s`)
  return out
}

function dotClassOf(it: ApprovalItem): string {
  if (it.status === 'pending') return 'waiting_approval'
  if (it.status === 'approved') return 'succeeded'
  if (it.status === 'rejected' || it.status === 'expired') return 'failed'
  return 'idle'
}

async function loadProjects() {
  try {
    const r = await api.get('/projects')
    projects.value = Array.isArray(r) ? r : []
  } catch { /* ignore */ }
}

async function loadList(silent = false) {
  if (!silent) loading.value = true
  try {
    const q: Record<string, string> = {
      scope: scope.value,
      kind: kindFilter.value,
      limit: '150'
    }
    if (projectFilter.value) q.project_id = projectFilter.value
    if (scope.value === 'history' && decisionFilter.value) q.decision = decisionFilter.value
    if (keyword.value.trim()) q.q = keyword.value.trim()
    const res = await api.get('/approvals', q)
    if (res?.counts) counts.value = res.counts
    items.value = Array.isArray(res?.items) ? res.items : []

    if (!scopeInitialized.value) {
      scopeInitialized.value = true
      const qId = String(route.query.id || '')
      if (qId) {
        selectedId.value = qId
      } else if (scope.value === 'mine' && counts.value.mine === 0 && counts.value.pending > 0) {
        scope.value = 'pending'
        return
      } else if (scope.value === 'mine' && counts.value.pending === 0 && counts.value.history > 0) {
        scope.value = 'history'
        return
      }
    }

    if (items.value.length) {
      if (!selectedId.value || !items.value.some(i => i.id === selectedId.value)) {
        selectItem(items.value[0], true)
      }
    } else if (!selectedId.value || scope.value !== 'history') {
      selectedId.value = ''
      detail.value = null
    }
  } catch (e) {
    if (!silent) message.error(errMsg(e))
  } finally {
    if (!silent) loading.value = false
  }
}

async function selectItem(it: ApprovalItem, silent = false) {
  const changed = selectedId.value !== it.id
  selectedId.value = it.id
  if (changed) {
    commentText.value = ''
    logsOpen.value = false
  }
  await loadDetail(it, silent)
}

async function loadDetail(it: ApprovalItem, silent = false) {
  if (!silent) detailLoading.value = true
  try {
    const q: Record<string, string> = it.kind === 'workflow'
      ? { kind: 'workflow', build_id: it.build_id, step_index: String(it.step_index) }
      : { kind: 'deployment', deployment_id: it.deployment_id }
    detail.value = await api.get('/approvals/detail', q)
  } catch (e) {
    if (!silent) message.error(errMsg(e))
  } finally {
    if (!silent) detailLoading.value = false
  }
}

async function refreshAll(silent = false) {
  await loadList(silent)
  const cur = items.value.find(i => i.id === selectedId.value)
  if (cur) await loadDetail(cur, true)
}

async function submitDecision(approve: boolean) {
  const it = selectedItem.value
  if (!it || it.status !== 'pending' || !it.can_approve) return
  const c = commentText.value.trim()
  if (!approve) {
    if (!c) {
      message.warning('请先填写拒绝原因')
      return
    }
    const ok = await confirmDialog(dialog, {
      title: '确认拒绝该审批？',
      content: `将拒绝「${primaryTitle(it)}」，拒绝原因：${c}`,
      positiveText: '确认拒绝',
      negativeText: '取消',
      type: 'error'
    })
    if (!ok) return
  }

  submitting.value = true
  try {
    if (it.kind === 'workflow') {
      await api.post(`/builds/${it.build_id}/approval`, {
        step_index: it.step_index,
        approve,
        comment: c || undefined
      })
    } else {
      await api.post(`/deployments/${it.deployment_id}/approve`, {
        approve,
        comment: c || undefined
      })
    }
    message.success(approve ? '已批准通过，后续流程已恢复执行' : '已拒绝该审批并留存记录')
    commentText.value = ''
    window.dispatchEvent(new CustomEvent('kf:approvals-changed'))
    await loadList()
    if (items.value.length) {
      await selectItem(items.value[0], true)
    } else {
      selectedId.value = ''
      detail.value = null
    }
  } catch (e) {
    message.error(errMsg(e))
  } finally {
    submitting.value = false
  }
}

function openSource(it: ApprovalItem) {
  if (it.kind === 'deployment') {
    router.push('/deployments')
  } else if (it.run_id) {
    router.push(`/runs/${it.run_id}${it.build_id ? `?job=${it.build_id}` : ''}`)
  } else {
    router.push(`/builds?id=${it.build_id}`)
  }
}

function openJobRun(jobId: string) {
  const rId = detail.value?.run?.id
  if (rId) router.push(`/runs/${rId}?job=${jobId}`)
  else router.push(`/builds?id=${jobId}`)
}

watch([scope, kindFilter, projectFilter, decisionFilter], () => {
  if (scope.value !== 'history') decisionFilter.value = null
  loadList()
})

let kwTimer: number | undefined
watch(keyword, () => {
  if (kwTimer) clearTimeout(kwTimer)
  kwTimer = window.setTimeout(() => loadList(true), 220)
})

onMounted(async () => {
  await loadProjects()
  await loadList()
  listTimer = window.setInterval(() => refreshAll(true), 10000)
  tickTimer = window.setInterval(() => { nowMs.value = Date.now() }, 30000)
})

onUnmounted(() => {
  if (listTimer) clearInterval(listTimer)
  if (tickTimer) clearInterval(tickTimer)
  if (kwTimer) clearTimeout(kwTimer)
})
</script>

<template>
  <div class="kf-page ap-page">
    <div class="kf-head">
      <div>
        <h1 class="kf-title">审批中心</h1>
        <div class="kf-sub">统一收口工作流门禁与环境部署审批，留存意见与发布台账</div>
      </div>
      <div class="kf-flex">
        <n-button size="small" @click="router.push('/audit')">
          <template #icon><Bell :size="13" /></template>
          通知规则
        </n-button>
        <n-button size="small" :loading="loading" @click="refreshAll(false)">
          <template #icon><RefreshCw :size="13" /></template>
          刷新
        </n-button>
      </div>
    </div>

    <!-- 自定义精致分段 Tab + 筛选栏 -->
    <div class="ap-toolbar">
      <div class="ap-seg-tabs" role="tablist">
        <button
          type="button"
          class="ap-seg-btn"
          :class="{ active: scope === 'mine' }"
          @click="scope = 'mine'"
        >
          <span>待我审批</span>
          <span class="ap-seg-num kf-num" :class="{ hot: counts.mine > 0 }">{{ counts.mine }}</span>
        </button>
        <button
          type="button"
          class="ap-seg-btn"
          :class="{ active: scope === 'pending' }"
          @click="scope = 'pending'"
        >
          <span>全部待审</span>
          <span class="ap-seg-num kf-num">{{ counts.pending }}</span>
        </button>
        <button
          type="button"
          class="ap-seg-btn"
          :class="{ active: scope === 'history' }"
          @click="scope = 'history'"
        >
          <span>审批历史</span>
          <span class="ap-seg-num kf-num">{{ counts.history }}</span>
        </button>
      </div>

      <div class="kf-flex" style="gap:8px">
        <n-select v-model:value="kindFilter" :options="kindOptions" size="small" style="width:116px" />
        <n-select v-model:value="projectFilter" :options="projectOptions" clearable placeholder="全部项目" size="small" style="width:132px" />
        <n-select v-if="scope === 'history'" v-model:value="decisionFilter" :options="decisionOptions" clearable placeholder="全部结果" size="small" style="width:106px" />
        <n-input v-model:value="keyword" clearable size="small" placeholder="搜索节点 / 项目 / 意见" style="width:200px">
          <template #prefix><Search :size="13" style="color:var(--kf-muted)" /></template>
        </n-input>
      </div>
    </div>

    <!-- 全高一体化分栏收件箱 -->
    <div class="ap-shell">
      <!-- 左栏：列表 -->
      <aside class="ap-list-col">
        <div v-if="loading && !items.length" class="ap-list-empty">
          <span class="kf-muted">加载审批记录中…</span>
        </div>
        <div v-else-if="!items.length" class="ap-list-empty">
          <n-empty
            size="small"
            :description="scope === 'mine' ? '当前没有需要你审批的项' : scope === 'pending' ? '当前没有待处理的审批' : '暂无符合条件的审批历史'"
          />
          <n-button v-if="scope === 'mine' && counts.history > 0" size="tiny" quaternary type="primary" style="margin-top:8px" @click="scope = 'history'">
            查看审批历史（{{ counts.history }}）
          </n-button>
        </div>
        <div v-else class="ap-list-scroll">
          <button
            v-for="it in items"
            :key="it.id"
            type="button"
            class="ap-item"
            :class="{ active: selectedId === it.id }"
            @click="selectItem(it)"
          >
            <div class="ap-item-l1">
              <span class="ap-item-heading">
                <i class="kf-status-dot" :class="dotClassOf(it)" />
                <span class="ap-item-name">{{ primaryTitle(it) }}</span>
              </span>
              <span class="ap-item-time kf-num">{{ rowRightTime(it) }}</span>
            </div>
            <div class="ap-item-crumb">{{ crumbLine(it) }}</div>
            <div class="ap-item-l3">
              <div class="ap-item-meta">
                <span class="ap-kind-pill" :class="it.kind">{{ it.kind === 'deployment' ? '部署' : '工作流' }}</span>
                <span v-if="it.branch" class="ap-branch">
                  <GitBranch :size="10.5" />
                  <span>{{ it.branch }}</span>
                </span>
                <span class="kf-muted">{{ it.trigger_by || '—' }}</span>
              </div>
              <span v-if="it.status === 'pending' && it.can_approve" class="ap-state-txt is-mine">待我放行</span>
              <span v-else-if="it.status === 'pending'" class="ap-state-txt">仅查看</span>
              <span v-else class="ap-state-txt" :class="'st-' + it.status">{{ statusMeta[it.status]?.label || it.status }}</span>
            </div>
            <div v-if="it.status !== 'pending' && it.comment" class="ap-item-comment">
              “{{ it.comment }}”
            </div>
          </button>
        </div>
      </aside>

      <!-- 右栏：三段式固定决策工作台 -->
      <section class="ap-detail-col">
        <div v-if="!selectedItem" class="ap-detail-empty">
          <ShieldCheck :size="28" :stroke-width="1.5" style="color:var(--kf-muted);opacity:0.6" />
          <div class="kf-muted" style="margin-top:8px">选择左侧任意审批项查看详情与决策</div>
        </div>
        <template v-else>
          <!-- 顶区：固定头部 + 单行元信息 -->
          <header class="ap-d-head">
            <div class="ap-d-head-row">
              <div style="min-width:0;flex:1">
                <div class="ap-d-eyebrow">
                  <n-tag size="tiny" :bordered="false" :type="selectedItem.kind === 'deployment' ? 'info' : 'primary'">
                    {{ selectedItem.kind === 'deployment' ? '环境部署审批' : '工作流节点审批' }}
                  </n-tag>
                  <span class="ap-d-crumb">{{ crumbParts(selectedItem).join(' / ') }}</span>
                  <n-tag size="tiny" :bordered="false" :type="statusMeta[selectedItem.status]?.type || 'default'">
                    {{ statusMeta[selectedItem.status]?.label || selectedItem.status }}
                  </n-tag>
                </div>
                <div class="ap-d-title-row">
                  <h2 class="ap-d-title">{{ primaryTitle(selectedItem) }}</h2>
                  <span class="ap-d-id kf-mono">#{{ (selectedItem.deployment_id || selectedItem.run_id || selectedItem.build_id || '').slice(0, 8) }}</span>
                </div>
              </div>
              <n-button size="small" secondary icon-placement="right" @click="openSource(selectedItem)">
                {{ selectedItem.kind === 'deployment' ? '查看部署记录' : '查看运行链路' }}
                <template #icon><ArrowUpRight :size="13" /></template>
              </n-button>
            </div>

            <div class="ap-d-meta-strip">
              <span v-if="selectedItem.branch" class="ap-meta-seg">
                <GitBranch :size="12" />
                <span class="kf-mono">{{ selectedItem.branch }}</span>
                <span v-if="selectedItem.commit_sha" class="ap-sha-pill kf-mono">@{{ selectedItem.commit_sha.slice(0, 7) }}</span>
              </span>
              <span class="ap-meta-seg">发起 <b>{{ selectedItem.trigger_by || '—' }}</b></span>
              <span class="ap-meta-seg">审批人 <b>{{ formatApprovers(selectedItem.approvers) }}</b></span>
              <span class="ap-meta-seg kf-num">
                <Clock :size="12" />
                {{ selectedItem.status === 'pending' ? waitSummary(selectedItem) : `提交于 ${shortLocal(selectedItem.created_at)}` }}
              </span>
            </div>
          </header>

          <!-- 中区：独立滚动上下文 -->
          <div class="ap-d-body">
            <n-spin :show="detailLoading" style="min-height:120px">
              <!-- 历史结论置顶 -->
              <div v-if="selectedItem.status !== 'pending'" class="ap-result-card" :class="'st-' + selectedItem.status">
                <div class="ap-result-top">
                  <div class="kf-flex" style="gap:8px">
                    <n-tag size="small" :bordered="false" :type="statusMeta[selectedItem.status]?.type || 'default'">
                      {{ statusMeta[selectedItem.status]?.label || selectedItem.status }}
                    </n-tag>
                    <span class="ap-result-actor">
                      {{ selectedItem.approver ? `处理人：${selectedItem.approver}` : '系统自动处理' }}
                    </span>
                  </div>
                  <span class="kf-muted kf-num">{{ toLocal(selectedItem.decided_at || selectedItem.created_at) }}</span>
                </div>
                <div class="ap-result-comment">{{ selectedItem.comment || '（未填写审批意见）' }}</div>
              </div>

              <!-- 工作流节点专属上下文 -->
              <template v-if="selectedItem.kind === 'workflow' && detail?.kind === 'workflow'">
                <div v-if="paramEntries.length" class="ap-block">
                  <div class="ap-block-hd">触发参数</div>
                  <div class="kf-flex" style="gap:6px">
                    <n-tag v-for="[k, v] in paramEntries" :key="k" size="tiny" :bordered="false" class="kf-mono">{{ k }}={{ v }}</n-tag>
                  </div>
                </div>

                <div v-if="detail.run?.jobs?.length" class="ap-block">
                  <div class="ap-block-hd">本轮任务执行摘要</div>
                  <div class="ap-job-wrap">
                    <button
                      v-for="j in detail.run.jobs"
                      :key="j.id"
                      type="button"
                      class="ap-job-pill"
                      :class="{ current: j.id === selectedItem.build_id }"
                      @click="openJobRun(j.id)"
                    >
                      <i class="kf-status-dot" :class="j.status" />
                      <span class="ap-job-pill-name">{{ j.job_name || j.job_key }}</span>
                      <span class="ap-job-pill-st" :class="'st-' + j.status">{{ jobStatusLabel[j.status]?.label || j.status }}</span>
                      <ArrowUpRight :size="11" class="ap-job-pill-arrow" />
                    </button>
                  </div>
                </div>

                <div v-if="detail.artifacts?.length" class="ap-block">
                  <div class="ap-block-hd">
                    <Package :size="12.5" />
                    <span>关联构建制品（{{ detail.artifacts.length }}）</span>
                  </div>
                  <div class="ap-art-table">
                    <div v-for="a in detail.artifacts" :key="a.id" class="ap-art-item">
                      <FileArchive :size="13.5" class="ap-art-ico" />
                      <span class="ap-art-fname">{{ a.name }}</span>
                      <span v-if="a.job_name" class="ap-art-job">{{ a.job_name }}</span>
                      <span class="ap-art-size kf-num">{{ a.size_text }}</span>
                      <span class="ap-art-sha kf-mono">{{ String(a.sha256 || '').slice(0, 8) }}</span>
                      <n-button size="tiny" text type="primary" @click="downloadWithTicket(`/api/artifacts/${a.id}/download`)">下载</n-button>
                    </div>
                  </div>
                </div>

                <div v-if="detail.recent_logs?.length" class="ap-block">
                  <button type="button" class="ap-log-toggle" @click="logsOpen = !logsOpen">
                    <span class="kf-flex" style="gap:6px">
                      <Terminal :size="12.5" />
                      <span>近期日志预览（最后 {{ detail.recent_logs.length }} 行）</span>
                    </span>
                    <ChevronDown v-if="logsOpen" :size="13" />
                    <ChevronRight v-else :size="13" />
                  </button>
                  <pre v-if="logsOpen" class="kf-log" style="margin-top:8px;max-height:200px">{{ detail.recent_logs.map((l: any) => l.line).join('\n') }}</pre>
                </div>
              </template>

              <!-- 环境部署专属上下文 -->
              <template v-else-if="selectedItem.kind === 'deployment' && detail?.kind === 'deployment'">
                <div class="ap-block">
                  <div class="ap-block-hd">目标环境策略</div>
                  <div class="kf-flex" style="gap:6px">
                    <n-tag size="tiny" :bordered="false">{{ strategyLabel[selectedItem.strategy] || selectedItem.strategy || '滚动发布' }}</n-tag>
                    <n-tag v-for="t in envMetaTags(detail.environment?.config)" :key="t" size="tiny" :bordered="false">{{ t }}</n-tag>
                  </div>
                </div>

                <div class="ap-block">
                  <div class="ap-block-hd">版本变更对比</div>
                  <div class="ap-diff-grid">
                    <div class="ap-diff-box">
                      <div class="ap-diff-label">当前线上版本</div>
                      <template v-if="detail.current_live">
                        <div class="kf-mono ap-diff-sha">#{{ detail.current_live.build_id.slice(0, 8) }}</div>
                        <div class="kf-muted" style="font-size:11.5px;margin-top:2px">
                          {{ detail.current_live.branch || '—' }}
                          <span v-if="detail.current_live.commit_sha"> @{{ detail.current_live.commit_sha.slice(0, 7) }}</span>
                        </div>
                        <div class="kf-muted" style="font-size:11px">{{ shortLocal(detail.current_live.at) }}</div>
                      </template>
                      <div v-else class="kf-muted" style="font-size:12px">首次部署（暂无历史版本）</div>
                    </div>
                    <div class="ap-diff-box next">
                      <div class="ap-diff-label">待发布目标版本</div>
                      <div class="kf-mono ap-diff-sha">#{{ String(detail.target_build?.id || selectedItem.build_id).slice(0, 8) }}</div>
                      <div class="kf-muted" style="font-size:11.5px;margin-top:2px">
                        {{ detail.target_build?.branch || '—' }}
                        <span v-if="detail.target_build?.commit_sha"> @{{ detail.target_build.commit_sha.slice(0, 7) }}</span>
                      </div>
                      <div class="kf-muted" style="font-size:11px">发起：{{ selectedItem.trigger_by }}</div>
                    </div>
                  </div>
                </div>

                <div v-if="detail.artifacts?.length" class="ap-block">
                  <div class="ap-block-hd">
                    <Package :size="12.5" />
                    <span>目标构建制品（{{ detail.artifacts.length }}）</span>
                  </div>
                  <div class="ap-art-table">
                    <div v-for="a in detail.artifacts" :key="a.id" class="ap-art-item">
                      <FileArchive :size="13.5" class="ap-art-ico" />
                      <span class="ap-art-fname">{{ a.name }}</span>
                      <span class="ap-art-size kf-num">{{ a.size_text }}</span>
                      <span class="ap-art-sha kf-mono">{{ String(a.sha256 || '').slice(0, 8) }}</span>
                      <n-button size="tiny" text type="primary" @click="downloadWithTicket(`/api/artifacts/${a.id}/download`)">下载</n-button>
                    </div>
                  </div>
                </div>
              </template>
            </n-spin>
          </div>

          <!-- 底区：吸底审批操作栏（永不滚出视口） -->
          <footer v-if="selectedItem.status === 'pending'" class="ap-d-foot">
            <template v-if="selectedItem.can_approve">
              <n-input
                v-model:value="commentText"
                type="textarea"
                :rows="2"
                maxlength="500"
                show-count
                placeholder="审批意见（批准选填；拒绝必填原因）"
              />
              <div class="ap-foot-bar">
                <div class="ap-chips">
                  <button
                    v-for="c in quickChips"
                    :key="c.label"
                    type="button"
                    class="ap-chip"
                    :class="{ reject: c.reject }"
                    @click="commentText = c.text"
                  >
                    {{ c.label }}
                  </button>
                </div>
                <div class="kf-flex" style="gap:8px;flex-shrink:0">
                  <n-button size="small" type="error" secondary :loading="submitting" @click="submitDecision(false)">
                    <template #icon><X :size="14" :stroke-width="2.2" /></template>
                    拒绝
                  </n-button>
                  <n-button size="small" type="primary" :loading="submitting" @click="submitDecision(true)">
                    <template #icon><Check :size="14" :stroke-width="2.2" /></template>
                    批准通过
                  </n-button>
                </div>
              </div>
            </template>
            <div v-else class="ap-readonly-note">
              当前账号不在指定审批人名单（{{ formatApprovers(selectedItem.approvers) }}）内，仅可查看详情。
            </div>
          </footer>
        </template>
      </section>
    </div>
  </div>
</template>

<style scoped>
.ap-page {
  display: flex;
  flex-direction: column;
  height: calc(100vh - var(--kf-header-h));
  overflow: hidden;
}

.ap-toolbar {
  display: flex;
  align-items: center;
  justify-content: space-between;
  flex-wrap: wrap;
  gap: 10px;
  margin-bottom: 12px;
  flex-shrink: 0;
}

/* 自定义柔和分段 Tab（3 套主题 × 亮/暗双模式高对比度） */
.ap-seg-tabs {
  display: inline-flex;
  align-items: center;
  gap: 2px;
  padding: 3px;
  border-radius: var(--kf-radius-sm);
  background: var(--kf-surface-soft);
  border: 1px solid var(--kf-border);
}
.ap-seg-btn {
  display: inline-flex;
  align-items: center;
  gap: 6px;
  height: 26px;
  padding: 0 11px;
  border: 1px solid transparent;
  border-radius: calc(var(--kf-radius-sm) - 2px);
  background: transparent;
  color: var(--kf-muted);
  font-size: 12.5px;
  font-weight: 500;
  cursor: pointer;
  transition: background-color 0.14s ease, color 0.14s ease, border-color 0.14s ease;
}
.ap-seg-btn:hover {
  color: var(--kf-ink);
}
.ap-seg-btn.active {
  background: var(--kf-surface);
  color: var(--kf-ink);
  font-weight: 600;
  border-color: var(--kf-border-strong);
  box-shadow: 0 1px 2px rgba(0, 0, 0, 0.06);
}
html.kf-dark .ap-seg-btn.active {
  background: var(--kf-elevated);
  color: var(--kf-ink);
  border-color: var(--kf-border-strong);
}
.ap-seg-num {
  display: inline-flex;
  align-items: center;
  justify-content: center;
  min-width: 17px;
  height: 16px;
  padding: 0 5px;
  border-radius: 999px;
  font-size: 10.5px;
  font-weight: 600;
  color: var(--kf-muted);
  background: color-mix(in srgb, var(--kf-border) 55%, transparent);
}
.ap-seg-num.hot {
  color: var(--kf-warn-ink);
  background: var(--kf-warn-bg);
}

/* 全高一体化分栏外框 */
.ap-shell {
  flex: 1;
  min-height: 460px;
  display: grid;
  grid-template-columns: 348px minmax(0, 1fr);
  background: var(--kf-surface);
  border: 1px solid var(--kf-border);
  border-radius: var(--kf-radius);
  overflow: hidden;
}

/* 左栏 */
.ap-list-col {
  display: flex;
  flex-direction: column;
  min-height: 0;
  border-right: 1px solid var(--kf-border);
  background: color-mix(in srgb, var(--kf-surface-soft) 50%, var(--kf-surface));
}
.ap-list-scroll {
  flex: 1;
  overflow-y: auto;
}
.ap-list-empty {
  flex: 1;
  display: flex;
  flex-direction: column;
  align-items: center;
  justify-content: center;
  padding: 36px 18px;
  text-align: center;
}

.ap-item {
  position: relative;
  display: flex;
  flex-direction: column;
  gap: 5px;
  width: 100%;
  text-align: left;
  padding: 12px 14px 11px 16px;
  border: none;
  border-bottom: 1px solid var(--kf-border);
  background: transparent;
  cursor: pointer;
  transition: background-color 0.12s ease;
}
.ap-item:hover {
  background: var(--kf-surface-hover);
}
.ap-item.active {
  background: var(--kf-surface);
}
.ap-item.active::before {
  content: '';
  position: absolute;
  left: 0;
  top: 0;
  bottom: 0;
  width: 3px;
  background: var(--kf-primary);
}
.ap-item-l1 {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 8px;
}
.ap-item-heading {
  display: inline-flex;
  align-items: center;
  gap: 7px;
  min-width: 0;
}
.ap-item-name {
  font-size: 13.5px;
  font-weight: 600;
  color: var(--kf-ink);
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}
.ap-item-time {
  font-size: 11px;
  color: var(--kf-muted);
  white-space: nowrap;
  flex-shrink: 0;
}
.ap-item-crumb {
  font-size: 12px;
  color: var(--kf-muted);
  padding-left: 14px;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}
.ap-item-l3 {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 8px;
  padding-left: 14px;
  margin-top: 2px;
}
.ap-item-meta {
  display: inline-flex;
  align-items: center;
  gap: 7px;
  min-width: 0;
  font-size: 11.5px;
}
.ap-kind-pill {
  padding: 0 6px;
  height: 18px;
  line-height: 18px;
  border-radius: 4px;
  font-size: 10.5px;
  font-weight: 500;
  background: var(--kf-primary-soft);
  color: var(--kf-primary);
  flex-shrink: 0;
}
.ap-kind-pill.deployment {
  background: var(--kf-info-bg);
  color: var(--kf-info-ink);
}
.ap-branch {
  display: inline-flex;
  align-items: center;
  gap: 3px;
  font-family: 'JetBrains Mono', 'SF Mono', Menlo, monospace;
  font-size: 11px;
  color: var(--kf-ink-2);
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}
.ap-state-txt {
  font-size: 11px;
  font-weight: 500;
  color: var(--kf-muted);
  flex-shrink: 0;
}
.ap-state-txt.is-mine { color: var(--kf-warn-ink); font-weight: 600; }
.ap-state-txt.st-approved { color: var(--kf-success-ink); }
.ap-state-txt.st-rejected,
.ap-state-txt.st-expired { color: var(--kf-danger-ink); }
.ap-item-comment {
  margin: 2px 0 0 14px;
  font-size: 11.5px;
  color: var(--kf-ink-2);
  background: var(--kf-surface-soft);
  border-radius: 4px;
  padding: 3px 7px;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}

/* 右栏三段固定布局 */
.ap-detail-col {
  display: flex;
  flex-direction: column;
  min-height: 0;
  min-width: 0;
  overflow: hidden;
  background: var(--kf-surface);
}
.ap-detail-empty {
  flex: 1;
  display: flex;
  flex-direction: column;
  align-items: center;
  justify-content: center;
  padding: 40px;
}

.ap-d-head {
  flex-shrink: 0;
  padding: 15px 20px 13px;
  border-bottom: 1px solid var(--kf-border);
}
.ap-d-head-row {
  display: flex;
  align-items: flex-start;
  justify-content: space-between;
  gap: 12px;
}
.ap-d-eyebrow {
  display: flex;
  align-items: center;
  gap: 8px;
  flex-wrap: wrap;
}
.ap-d-crumb {
  font-size: 12px;
  color: var(--kf-muted);
}
.ap-d-title-row {
  display: flex;
  align-items: baseline;
  gap: 9px;
  margin-top: 6px;
  flex-wrap: wrap;
}
.ap-d-title {
  margin: 0;
  font-size: 17px;
  font-weight: 650;
  color: var(--kf-ink);
  letter-spacing: -0.01em;
}
.ap-d-id {
  font-size: 12px;
  color: var(--kf-muted);
}
.ap-d-meta-strip {
  display: flex;
  align-items: center;
  flex-wrap: wrap;
  gap: 6px 16px;
  margin-top: 10px;
  font-size: 12px;
  color: var(--kf-muted);
}
.ap-meta-seg {
  display: inline-flex;
  align-items: center;
  gap: 5px;
}
.ap-meta-seg b {
  color: var(--kf-ink-2);
  font-weight: 500;
}
.ap-sha-pill {
  font-size: 11px;
  padding: 0 5px;
  border-radius: 4px;
  background: var(--kf-surface-soft);
  border: 1px solid var(--kf-border);
  color: var(--kf-ink-2);
}

.ap-d-body {
  flex: 1;
  min-height: 0;
  overflow-y: auto;
  padding: 14px 20px;
}

.ap-result-card {
  position: relative;
  overflow: hidden;
  padding: 11px 14px 11px 16px;
  border-radius: var(--kf-radius-sm);
  border: 1px solid var(--kf-border);
  background: var(--kf-surface-soft);
  margin-bottom: 14px;
}
.ap-result-card::before {
  content: '';
  position: absolute;
  left: 0;
  top: 0;
  bottom: 0;
  width: 3px;
  background: var(--kf-border-strong);
}
.ap-result-card.st-approved::before { background: var(--kf-success-ink); }
.ap-result-card.st-rejected::before,
.ap-result-card.st-expired::before { background: var(--kf-danger-ink); }
.ap-result-top {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 8px;
  flex-wrap: wrap;
}
.ap-result-actor {
  font-size: 12.5px;
  font-weight: 600;
  color: var(--kf-ink);
}
.ap-result-comment {
  margin-top: 6px;
  font-size: 12.5px;
  color: var(--kf-ink-2);
  white-space: pre-wrap;
  line-height: 1.5;
}

.ap-block {
  margin-bottom: 16px;
}
.ap-block:last-child {
  margin-bottom: 4px;
}
.ap-block-hd {
  display: flex;
  align-items: center;
  gap: 6px;
  font-size: 12px;
  font-weight: 600;
  color: var(--kf-ink-2);
  margin-bottom: 8px;
}

/* 流式任务执行摘要 Pill */
.ap-job-wrap {
  display: flex;
  flex-wrap: wrap;
  gap: 6px;
}
.ap-job-pill {
  display: inline-flex;
  align-items: center;
  gap: 6px;
  height: 29px;
  padding: 0 10px;
  border-radius: var(--kf-radius-sm);
  border: 1px solid var(--kf-border);
  background: var(--kf-surface-soft);
  color: var(--kf-ink);
  font-size: 12px;
  cursor: pointer;
  transition: border-color 0.12s ease, background-color 0.12s ease;
}
.ap-job-pill:hover {
  border-color: var(--kf-primary-border);
  background: var(--kf-surface-hover);
}
.ap-job-pill.current {
  border-color: var(--kf-primary-border);
  background: var(--kf-primary-soft);
}
.ap-job-pill-name {
  font-weight: 500;
  white-space: nowrap;
}
.ap-job-pill-st {
  font-size: 11px;
  color: var(--kf-muted);
}
.ap-job-pill-st.st-succeeded { color: var(--kf-success-ink); }
.ap-job-pill-st.st-waiting_approval,
.ap-job-pill-st.st-warning { color: var(--kf-warn-ink); }
.ap-job-pill-st.st-failed { color: var(--kf-danger-ink); }
.ap-job-pill-st.st-running { color: var(--kf-primary); }
.ap-job-pill-arrow { color: var(--kf-muted); }

/* 紧凑单行制品列表 */
.ap-art-table {
  border: 1px solid var(--kf-border);
  border-radius: var(--kf-radius-sm);
  overflow: hidden;
  background: var(--kf-surface);
}
.ap-art-item {
  display: flex;
  align-items: center;
  gap: 10px;
  padding: 7px 12px;
  font-size: 12.5px;
  transition: background-color 0.12s ease;
}
.ap-art-item + .ap-art-item {
  border-top: 1px solid var(--kf-border);
}
.ap-art-item:hover {
  background: var(--kf-surface-soft);
}
.ap-art-ico {
  color: var(--kf-muted);
  flex-shrink: 0;
}
.ap-art-fname {
  font-weight: 500;
  color: var(--kf-ink);
  flex: 1;
  min-width: 0;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}
.ap-art-job {
  font-size: 11.5px;
  color: var(--kf-muted);
  white-space: nowrap;
  flex-shrink: 0;
}
.ap-art-size {
  font-size: 11.5px;
  color: var(--kf-ink-2);
  min-width: 58px;
  text-align: right;
  flex-shrink: 0;
}
.ap-art-sha {
  font-size: 11px;
  color: var(--kf-muted);
  min-width: 62px;
  text-align: right;
  flex-shrink: 0;
}

.ap-log-toggle {
  width: 100%;
  display: flex;
  align-items: center;
  justify-content: space-between;
  padding: 7px 11px;
  border-radius: var(--kf-radius-sm);
  border: 1px solid var(--kf-border);
  background: var(--kf-surface-soft);
  color: var(--kf-ink-2);
  font-size: 12px;
  font-weight: 500;
  cursor: pointer;
}
.ap-log-toggle:hover {
  border-color: var(--kf-border-strong);
}

.ap-diff-grid {
  display: grid;
  grid-template-columns: repeat(2, minmax(0, 1fr));
  gap: 10px;
}
.ap-diff-box {
  padding: 10px 12px;
  border-radius: var(--kf-radius-sm);
  border: 1px solid var(--kf-border);
  background: var(--kf-surface-soft);
}
.ap-diff-box.next {
  border-color: var(--kf-primary-border);
  background: var(--kf-primary-soft);
}
.ap-diff-label {
  font-size: 11px;
  color: var(--kf-muted);
  margin-bottom: 4px;
}
.ap-diff-sha {
  font-size: 14px;
  font-weight: 700;
  color: var(--kf-ink);
}

/* 吸底决策栏 */
.ap-d-foot {
  flex-shrink: 0;
  padding: 12px 20px 14px;
  border-top: 1px solid var(--kf-border);
  background: color-mix(in srgb, var(--kf-surface-soft) 55%, var(--kf-surface));
}
.ap-foot-bar {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 10px;
  margin-top: 9px;
  flex-wrap: wrap;
}
.ap-chips {
  display: flex;
  align-items: center;
  flex-wrap: wrap;
  gap: 6px;
}
.ap-chip {
  padding: 2.5px 10px;
  border-radius: 999px;
  border: 1px solid var(--kf-border);
  background: var(--kf-surface);
  color: var(--kf-ink-2);
  font-size: 11.5px;
  cursor: pointer;
  transition: border-color 0.14s ease, color 0.14s ease, background-color 0.14s ease;
}
.ap-chip:hover {
  border-color: var(--kf-primary-border);
  color: var(--kf-primary);
  background: var(--kf-primary-soft);
}
.ap-chip.reject:hover {
  border-color: var(--kf-danger-border);
  color: var(--kf-danger-ink);
  background: var(--kf-danger-bg);
}

.ap-readonly-note {
  font-size: 12.5px;
  color: var(--kf-muted);
  text-align: center;
  padding: 4px 0;
}

@media (max-width: 1024px) {
  .ap-page { height: auto; overflow: visible; }
  .ap-shell { grid-template-columns: 1fr; height: auto; overflow: visible; }
  .ap-list-col { border-right: none; border-bottom: 1px solid var(--kf-border); max-height: 300px; }
  .ap-detail-col { overflow: visible; }
  .ap-d-body { overflow: visible; }
}
</style>
