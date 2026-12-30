<script setup lang="ts">
import { computed, onMounted, ref } from 'vue'
import { useRouter } from 'vue-router'
import {
  Workflow, CheckCircle2, AlertTriangle, Clock, Plus, ArrowRight, AlertCircle, Activity
} from 'lucide-vue-next'
import KfTable from '@/components/common/KfTable.vue'
import { api } from '@/api'
import { toLocal, timeAgo } from '@/time'

const router = useRouter()
const builds = ref<any[]>([])
const runs = ref<any[]>([])
const pipelines = ref<any[]>([])
const deployments = ref<any[]>([])
const testRuns = ref<any[]>([])
const pendingApprovals = ref<any[]>([])
const schedules = ref<any[]>([])
const monitors = ref<any[]>([])
const agents = ref<any[]>([])

const downMonitors = computed(() => monitors.value.filter((m: any) => m.status === 'down'))
const monitorUpCount = computed(() => monitors.value.filter((m: any) => m.status === 'up').length)
const onlineAgents = computed(() => agents.value.filter((a: any) => a.online))
const avgAgentCpu = computed(() => {
  const wm = onlineAgents.value.filter((a: any) => a.metrics && a.metrics.mem_total_bytes > 0)
  if (!wm.length) return null
  return (wm.reduce((s: number, a: any) => s + Number(a.metrics.cpu_percent || 0), 0) / wm.length).toFixed(0)
})

const myApprovalCount = computed(() => pendingApprovals.value.filter((p: any) => p.can_approve).length)
const failedBuildsCount = computed(() => builds.value.filter((b: any) => b.status === 'failed').length)
const runningBuildsCount = computed(() => builds.value.filter((b: any) => b.status === 'running').length)
const activePipelinesCount = computed(() => pipelines.value.filter((p: any) => p.enabled !== false).length)

const statusType: Record<string, 'success' | 'error' | 'info' | 'primary' | 'warning'> = {
  queued: 'info', running: 'primary', succeeded: 'success', failed: 'error', canceled: 'warning', awaiting_approval: 'warning', waiting_approval: 'warning'
}
const statusText: Record<string, string> = {
  queued: '排队中', running: '运行中', succeeded: '成功', failed: '失败', canceled: '已取消', awaiting_approval: '待审批', waiting_approval: '待审批'
}

const passRate = computed<number | null>(() => {
  const t = testRuns.value.reduce((a, r) => a + (r.total || 0), 0)
  const p = testRuns.value.reduce((a, r) => a + (r.passed || 0), 0)
  return t ? Math.round((p / t) * 1000) / 10 : null
})

// 行动队列：优先展示待审批、运行中、失败的近期运行
const actionQueue = computed(() => {
  const src = runs.value.length ? runs.value : builds.value
  const weight = (s: string) => (s === 'waiting_approval' || s === 'awaiting_approval' ? 0 : s === 'running' ? 1 : s === 'failed' ? 2 : 3)
  return [...src]
    .sort((a, b) => weight(a.status) - weight(b.status))
    .slice(0, 6)
})

const columns = [
  { title: '构建', key: 'id', width: 110 },
  { title: '项目', key: 'project_name', width: 150 },
  { title: '工作流', key: 'pipeline_name' },
  { title: '执行位置', key: 'targetLabel', width: 120 },
  { title: '分支', key: 'branch', width: 110 },
  { title: '状态', key: 'status', width: 90 },
  { title: '开始时间', key: 'started_at', width: 170 }
]

const rows = computed(() => {
  const seen = new Set<string>()
  const byRun = new Map<string, any[]>()
  for (const b of builds.value) {
    if (b.run_id) {
      if (!byRun.has(b.run_id)) byRun.set(b.run_id, [])
      byRun.get(b.run_id)!.push(b)
    }
  }
  const aggStatus = (jobs: any[]) => {
    const sts = jobs.map(j => j.status)
    if (sts.includes('waiting_approval')) return 'waiting_approval'
    if (sts.includes('running')) return 'running'
    if (sts.includes('queued')) return 'queued'
    if (sts.includes('failed')) return 'failed'
    if (sts.includes('canceled')) return 'canceled'
    return 'succeeded'
  }
  const out: any[] = []
  for (const b of builds.value) {
    const pl = pipelines.value.find(p => p.id === b.pipeline_id)
    const tk = pl?.target_kind || b.target_kind || ''
    const targetLabel = tk === 'local' ? '本机' : tk === 'docker' ? 'Docker' : tk === 'ssh' ? 'SSH 服务器' : tk === 'agent' ? '探针' : tk === 'remote' ? `异机 · ${pl?.target_server || ''}` : '—'
    if (b.run_id) {
      if (seen.has(b.run_id)) continue
      seen.add(b.run_id)
      const jobs = byRun.get(b.run_id)!
      if (jobs.length > 1) {
        out.push({
          ...b,
          id: b.run_id,
          run_id: b.run_id,
          jobCount: jobs.length,
          pipeline_name: b.pipeline_name || pl?.name || '已删除工作流',
          project_name: b.project_name || '已删除项目',
          status: aggStatus(jobs),
          targetLabel: `${jobs.length} 任务`
        })
        continue
      }
    }
    const baseName = b.pipeline_name || pl?.name || '已删除工作流'
    const displayName = b.job_name && b.job_name !== baseName ? `${baseName} · ${b.job_name}` : baseName
    out.push({
      ...b,
      jobCount: 1,
      pipeline_name: displayName,
      project_name: b.project_name || '已删除项目',
      targetLabel
    })
    if (out.length >= 12) break
  }
  return out
})

function openPendingApproval() {
  router.push('/approvals')
}

function openQueueItem(item: any) {
  if (item?.jobCount > 1 && item.run_id) router.push('/runs/' + item.run_id)
  else if (runs.value.length && item.id && !item.pipeline_id) router.push('/runs/' + item.id)
  else if (item?.run_id && runs.value.some(r => r.id === item.run_id)) router.push('/runs/' + item.run_id)
  else router.push('/builds?id=' + item.id)
}

async function load() {
  try {
    const [b, p, d, tr, pa, rs, sc, mon, ag] = await Promise.all([
      api.get('/builds').catch(() => []),
      api.get('/pipelines').catch(() => []),
      api.get('/deployments').catch(() => []),
      api.get('/test-runs').catch(() => []),
      api.get('/approvals/pending').catch(() => []),
      api.get('/runs').catch(() => []),
      api.get('/scheduler/jobs').catch(() => []),
      api.get('/monitors').catch(() => []),
      api.get('/agents').catch(() => []),
    ])
    builds.value = b || []; pipelines.value = p || []; deployments.value = d || []
    testRuns.value = tr || []; pendingApprovals.value = pa || []
    runs.value = rs || []; schedules.value = sc || []
    monitors.value = Array.isArray(mon) ? mon : []
    agents.value = Array.isArray(ag) ? ag : []
  } catch { /* keep old data */ }
}
onMounted(load)
</script>

<template>
  <div class="kf-page">
    <div class="kf-head">
      <div>
        <h1 class="kf-title">交付概览</h1>
      </div>
      <div class="kf-flex">
        <n-button size="small" @click="router.push('/flow-editor?new=1')">
          <template #icon><Plus :size="14" /></template>
          新建工作流
        </n-button>
        <n-button size="small" type="primary" icon-placement="right" @click="router.push('/pipelines')">
          前往任务区
          <template #icon><ArrowRight :size="14" /></template>
        </n-button>
      </div>
    </div>

    <!-- 待处理人工审批横幅 -->
    <div v-if="pendingApprovals.length" class="approval-banner">
      <div class="approval-left">
        <span class="approval-icon"><AlertCircle :size="16" :stroke-width="2" /></span>
        <div>
          <div class="approval-title">
            <span>待处理人工审批（{{ pendingApprovals.length }}）</span>
            <n-tag v-if="myApprovalCount" size="tiny" type="warning" :bordered="false">其中 {{ myApprovalCount }} 条需你放行</n-tag>
          </div>
          <div class="approval-sub">
            <n-tag size="tiny" :bordered="false" style="margin-right:4px">
              {{ pendingApprovals[0].kind === 'deployment' ? '环境部署' : '工作流节点' }}
            </n-tag>
            {{ pendingApprovals[0].project_name ? `${pendingApprovals[0].project_name} · ` : '' }}{{ pendingApprovals[0].step_name || pendingApprovals[0].pipeline_name || '发布审批' }}
            <span class="kf-mono">#{{ String(pendingApprovals[0].deployment_id || pendingApprovals[0].run_id || pendingApprovals[0].build_id || '').slice(0, 8) }}</span>
            正在等待审批确认
          </div>
        </div>
      </div>
      <n-button size="small" type="primary" secondary icon-placement="right" @click="openPendingApproval">
        前往审批中心
        <template #icon><ArrowRight :size="13" /></template>
      </n-button>
    </div>

    <!-- 拨测异常告警横幅 -->
    <div v-if="downMonitors.length" class="approval-banner monitor-down-banner">
      <div class="approval-left">
        <span class="approval-icon danger"><Activity :size="17" :stroke-width="2" /></span>
        <div>
          <div class="approval-title" style="color:var(--kf-danger-ink)">
            <span>服务拨测异常（{{ downMonitors.length }} 项）</span>
          </div>
          <div class="approval-sub">
            <b>{{ downMonitors[0].name }}</b>
            <span class="kf-mono" style="margin-left:6px">{{ downMonitors[0].target }}</span>
            <span v-if="downMonitors[0].last_error" style="margin-left:6px">· {{ downMonitors[0].last_error }}</span>
          </div>
        </div>
      </div>
      <n-button size="small" type="error" icon-placement="right" @click="router.push('/monitors')">
        前往排查
        <template #icon><ArrowRight :size="13" /></template>
      </n-button>
    </div>

    <!-- 4 项核心指标卡 -->
    <div class="kf-kpi-grid cols-4">
      <div class="kf-kpi-card clickable" @click="router.push('/pipelines')">
        <div class="kf-kpi-top">
          <span class="kf-kpi-label">活跃工作流</span>
          <span class="kf-kpi-icon"><Workflow :size="15" :stroke-width="1.9" /></span>
        </div>
        <div class="kf-kpi-val">{{ activePipelinesCount }}</div>
        <div class="kf-kpi-foot">共 {{ pipelines.length }} 条已配置工作流</div>
      </div>

      <div class="kf-kpi-card clickable" @click="router.push('/tests')">
        <div class="kf-kpi-top">
          <span class="kf-kpi-label">AI 接口用例通过率</span>
          <span class="kf-kpi-icon success"><CheckCircle2 :size="15" :stroke-width="1.9" /></span>
        </div>
        <template v-if="passRate !== null">
          <div class="kf-kpi-val success">{{ passRate }}%</div>
          <n-progress type="line" :percentage="passRate" :show-indicator="false" status="success" :height="5" />
        </template>
        <template v-else>
          <div class="kf-kpi-val muted">—</div>
          <div class="kf-kpi-foot">暂无测试批次</div>
        </template>
      </div>

      <div class="kf-kpi-card clickable" @click="router.push('/builds')">
        <div class="kf-kpi-top">
          <span class="kf-kpi-label">待排查失败运行</span>
          <span class="kf-kpi-icon" :class="failedBuildsCount ? 'danger' : 'success'">
            <AlertTriangle :size="15" :stroke-width="1.9" />
          </span>
        </div>
        <div class="kf-kpi-val" :class="failedBuildsCount ? 'danger' : ''">{{ failedBuildsCount }}</div>
        <div class="kf-kpi-foot">累计 {{ builds.length }} 次构建 · 运行中 {{ runningBuildsCount }}</div>
      </div>

      <div class="kf-kpi-card clickable" @click="router.push('/monitors')">
        <div class="kf-kpi-top">
          <span class="kf-kpi-label">持续监控 & 探针</span>
          <span class="kf-kpi-icon" :class="downMonitors.length ? 'danger' : 'success'">
            <Activity :size="15" :stroke-width="1.9" />
          </span>
        </div>
        <div class="kf-kpi-val" :class="downMonitors.length ? 'danger' : monitorUpCount ? 'success' : 'muted'">
          <template v-if="monitors.length">{{ monitorUpCount }} / {{ monitors.length }}</template>
          <template v-else>—</template>
        </div>
        <div class="kf-kpi-foot">
          探针在线 {{ onlineAgents.length }}/{{ agents.length }}<span v-if="avgAgentCpu !== null"> · CPU {{ avgAgentCpu }}%</span>
        </div>
      </div>
    </div>

    <!-- 等高双栏：行动队列 + 近期定时与部署 -->
    <div class="dash-mid-grid">
      <n-card size="small" class="dash-card">
        <template #header>
          <div class="card-hd">
            <b>行动队列（异常与活跃运行）</b>
            <n-button size="tiny" text type="primary" @click="router.push('/builds')">全部运行 →</n-button>
          </div>
        </template>
        <div v-if="actionQueue.length" class="queue-list">
          <div v-for="item in actionQueue" :key="item.id" class="queue-row" @click="openQueueItem(item)">
            <div class="queue-main">
              <n-tag size="tiny" :bordered="false" :type="statusType[item.status] || 'info'">{{ statusText[item.status] || item.status }}</n-tag>
              <span class="queue-name">{{ item.pipeline_name || item.name || '工作流运行' }}</span>
              <span v-if="item.project_name" class="kf-muted" style="font-size:11.5px">{{ item.project_name }}</span>
              <span class="kf-muted kf-mono" style="font-size:11px">#{{ String(item.id).slice(0, 8) }}</span>
              <span v-if="item.started_at || item.created_at" class="kf-muted" style="font-size:11px">· {{ timeAgo(item.started_at || item.created_at) }}</span>
            </div>
            <span class="queue-action">查看 <ArrowRight :size="12" /></span>
          </div>
        </div>
        <n-empty v-else description="暂无运行记录" size="small" class="kf-empty-compact" />
      </n-card>

      <n-card size="small" class="dash-card">
        <template #header>
          <div class="card-hd">
            <b>近期定时 & 最新部署</b>
            <div class="kf-flex" style="gap:10px">
              <n-button size="tiny" text type="primary" @click="router.push('/scheduler')">调度中心</n-button>
              <n-button size="tiny" text type="primary" @click="router.push('/deployments')">部署矩阵 →</n-button>
            </div>
          </div>
        </template>
        <div class="dash-right-body">
          <div v-if="schedules.length" class="sched-strip">
            <div v-for="sc in schedules.slice(0, 2)" :key="sc.id" class="sched-item">
              <span class="sched-name">
                <Clock :size="13" style="color:var(--kf-muted)" />
                {{ sc.name || sc.pipeline_name }}
              </span>
              <span class="kf-mono kf-muted" style="font-size:11px">{{ sc.cron || sc.cron_expr }}</span>
            </div>
          </div>

          <div v-if="deployments.length" class="dep-list">
            <div v-for="d in deployments.slice(0, 4)" :key="d.id" class="dep-row">
              <div>
                <b>{{ d.project_name }}</b> · <span class="kf-mono" style="color:var(--kf-primary)">{{ d.env_name }}</span>
                <div class="kf-muted" style="font-size:11px">{{ d.version || String(d.id).slice(0, 8) }} · {{ toLocal(d.at) }}</div>
              </div>
              <div class="kf-flex" style="gap:4px">
                <n-tag size="tiny" :bordered="false" :type="d.status === 'succeeded' ? 'success' : d.status === 'failed' ? 'error' : 'info'">
                  {{ d.strategy || statusText[d.status] || d.status }}
                </n-tag>
                <n-tag v-if="d.rollback_of" size="tiny" :bordered="false" type="warning">回滚</n-tag>
              </div>
            </div>
          </div>
          <div v-else class="dash-empty-fill">
            <n-empty description="暂无部署记录" size="small">
              <template #extra>
                <n-button size="tiny" secondary @click="router.push('/deployments')">前往配置环境</n-button>
              </template>
            </n-empty>
          </div>
        </div>
      </n-card>
    </div>

    <!-- 最近构建记录表 -->
    <n-card size="small">
      <template #header>
        <div class="card-hd">
          <b>最近构建</b>
          <n-button size="tiny" text type="primary" @click="router.push('/builds')">查看全部 →</n-button>
        </div>
      </template>
      <KfTable :columns="columns" :data="rows" clickable @row-click="(r: any) => openQueueItem(r)">
        <template #cell-id="{ row }"><span class="kf-mono">{{ String(row.id).slice(0, 8) }}</span></template>
        <template #cell-pipeline_name="{ row }">
          <span>{{ row.pipeline_name }}</span>
          <n-tag v-if="row.jobCount > 1" size="tiny" :bordered="false" style="margin-left:6px">{{ row.jobCount }} 任务</n-tag>
        </template>
        <template #cell-status="{ row }">
          <n-tag size="tiny" :bordered="false" :type="statusType[row.status] || 'info'">{{ statusText[row.status] || row.status }}</n-tag>
        </template>
        <template #cell-started_at="{ row }">
          <span :title="timeAgo(row.started_at)" class="kf-num">{{ toLocal(row.started_at) }}</span>
        </template>
      </KfTable>
    </n-card>
  </div>
</template>

<style scoped>
.approval-banner {
  position: relative;
  overflow: hidden;
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 12px;
  flex-wrap: wrap;
  padding: 11px 15px 11px 17px;
  border-radius: var(--kf-radius);
  background: var(--kf-surface);
  border: 1px solid var(--kf-border);
  margin-bottom: 14px;
}
.approval-banner::before {
  content: '';
  position: absolute;
  left: 0;
  top: 0;
  bottom: 0;
  width: 3px;
  background: var(--kf-warn-ink);
}
.monitor-down-banner::before {
  background: var(--kf-danger-ink);
}
.approval-icon.danger {
  background: var(--kf-danger-bg);
  border-color: var(--kf-danger-border);
  color: var(--kf-danger-ink);
}
.approval-left { display: flex; align-items: center; gap: 11px; min-width: 0; }
.approval-icon {
  width: 30px;
  height: 30px;
  border-radius: var(--kf-radius-sm);
  background: var(--kf-warn-bg);
  border: 1px solid var(--kf-warn-border);
  color: var(--kf-warn-ink);
  display: inline-flex;
  align-items: center;
  justify-content: center;
  flex-shrink: 0;
}
.approval-title {
  font-size: 13.5px;
  font-weight: 600;
  color: var(--kf-ink);
  display: flex;
  align-items: center;
  gap: 8px;
  flex-wrap: wrap;
}
.approval-sub { font-size: 12px; color: var(--kf-muted); margin-top: 2px; display: flex; align-items: center; flex-wrap: wrap; gap: 4px; }

.dash-mid-grid {
  display: grid;
  grid-template-columns: repeat(2, minmax(0, 1fr));
  gap: 12px;
  margin-bottom: 14px;
  align-items: stretch;
}
@media (max-width: 1000px) {
  .dash-mid-grid { grid-template-columns: 1fr; }
}
.dash-card {
  height: 100%;
  display: flex;
  flex-direction: column;
}
.dash-card :deep(.n-card__content) {
  flex: 1;
  display: flex;
  flex-direction: column;
}
.dash-right-body {
  flex: 1;
  display: flex;
  flex-direction: column;
}
.dash-empty-fill {
  flex: 1;
  display: flex;
  align-items: center;
  justify-content: center;
  padding: 18px 0;
}
.card-hd {
  display: flex;
  align-items: center;
  justify-content: space-between;
  width: 100%;
  gap: 8px;
}

.queue-list { display: flex; flex-direction: column; }
.queue-row {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 8px;
  padding: 8px 6px;
  border-radius: var(--kf-radius-sm);
  border-bottom: 1px dashed var(--kf-border);
  cursor: pointer;
  transition: background-color 0.12s ease;
}
.queue-row:last-child { border-bottom: none; }
.queue-row:hover { background: var(--kf-surface-soft); }
.queue-main { display: flex; align-items: center; gap: 8px; min-width: 0; flex: 1; }
.queue-name { font-size: 13px; font-weight: 500; color: var(--kf-ink); overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
.queue-action { display: inline-flex; align-items: center; gap: 3px; font-size: 12px; color: var(--kf-primary); flex-shrink: 0; }

.sched-strip { display: flex; flex-direction: column; gap: 6px; margin-bottom: 10px; padding-bottom: 10px; border-bottom: 1px dashed var(--kf-border); }
.sched-item { display: flex; align-items: center; justify-content: space-between; font-size: 12px; }
.sched-name { font-weight: 500; color: var(--kf-ink); display: inline-flex; align-items: center; gap: 6px; }
.dep-list { display: flex; flex-direction: column; gap: 8px; }
.dep-row {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 8px;
  padding: 8px 10px;
  border-radius: var(--kf-radius-sm);
  background: var(--kf-surface-soft);
  border: 1px solid var(--kf-border);
  font-size: 12px;
}
</style>
