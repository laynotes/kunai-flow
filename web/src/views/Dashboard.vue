<script setup lang="ts">
import { computed, onMounted, ref } from 'vue'
import { useRouter } from 'vue-router'
import KfTable from '@/components/KfTable.vue'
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

const myApprovalCount = computed(() => pendingApprovals.value.filter((p: any) => p.can_approve).length)
const failedBuildsCount = computed(() => builds.value.filter((b: any) => b.status === 'failed').length)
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
  { title: '构建', key: 'id', width: 120 },
  { title: '项目', key: 'project_name', width: 150 },
  { title: '工作流', key: 'pipeline_name' },
  { title: '执行位置', key: 'targetLabel', width: 140 },
  { title: '分支', key: 'branch', width: 110 },
  { title: '状态', key: 'status', width: 90 },
  { title: '开始时间', key: 'started_at', width: 170 }
]

const rows = computed(() => builds.value.slice(0, 12).map(b => {
  const pl = pipelines.value.find(p => p.id === b.pipeline_id)
  const tk = pl?.target_kind || b.target_kind || ''
  const targetLabel = tk === 'local' ? '本机' : tk === 'docker' ? 'Docker 容器' : tk === 'ssh' ? 'SSH 服务器' : tk === 'remote' ? `异机 · ${pl?.target_server || ''}` : '—'
  return {
    ...b,
    pipeline_name: b.pipeline_name || pl?.name || '已删除工作流',
    project_name: b.project_name || '已删除项目',
    targetLabel
  }
}))

function openPendingApproval() {
  const first = pendingApprovals.value[0]
  if (first?.run_id) router.push('/runs/' + first.run_id)
  else if (first?.build_id) router.push('/builds?id=' + first.build_id)
  else router.push('/builds')
}

function openQueueItem(item: any) {
  if (runs.value.length && item.id) router.push('/runs/' + item.id)
  else if (item.run_id) router.push('/runs/' + item.run_id)
  else router.push('/builds?id=' + item.id)
}

async function load() {
  try {
    const [b, p, d, tr, pa, rs, sc] = await Promise.all([
      api.get('/builds').catch(() => []),
      api.get('/pipelines').catch(() => []),
      api.get('/deployments').catch(() => []),
      api.get('/test-runs').catch(() => []),
      api.get('/approvals/pending').catch(() => []),
      api.get('/runs').catch(() => []),
      api.get('/scheduler/jobs').catch(() => []),
    ])
    builds.value = b || []; pipelines.value = p || []; deployments.value = d || []
    testRuns.value = tr || []; pendingApprovals.value = pa || []
    runs.value = rs || []; schedules.value = sc || []
  } catch { /* keep old data */ }
}
onMounted(load)
</script>

<template>
  <div class="kf-page">
    <div class="kf-head">
      <div>
        <h1 class="kf-title">交付概览</h1>
        <div class="kf-sub">待办审批 · 异常与活跃运行队列 · 近期定时预告与最新部署</div>
      </div>
      <div class="kf-flex">
        <n-button @click="router.push('/flow-editor?new=1')">新建工作流</n-button>
        <n-button type="primary" @click="router.push('/pipelines')">前往任务区</n-button>
      </div>
    </div>

    <!-- 待处理生产审批横幅 -->
    <div v-if="pendingApprovals.length" class="approval-banner">
      <div>
        <div class="approval-title">
          待处理的人工审批（{{ pendingApprovals.length }}）
          <n-tag v-if="myApprovalCount" size="tiny" type="warning" :bordered="false">其中 {{ myApprovalCount }} 条需你放行</n-tag>
        </div>
        <div class="approval-sub">
          {{ pendingApprovals[0].pipeline_name || pendingApprovals[0].workflow_name || '生产发布流水线' }}
          （#{{ String(pendingApprovals[0].run_id || pendingApprovals[0].build_id || '').slice(0, 8) }}）正在等待人工审批确认
        </div>
      </div>
      <n-button size="small" type="warning" @click="openPendingApproval">进入链路审批 →</n-button>
    </div>

    <!-- 3 项核心指标卡 -->
    <n-grid :cols="3" :x-gap="14" style="margin-bottom:16px">
      <n-gi>
        <n-card size="small">
          <n-statistic label="活跃工作流" :value="activePipelinesCount" />
          <template #footer><span class="kf-muted">共 {{ pipelines.length }} 条已配置工作流</span></template>
        </n-card>
      </n-gi>
      <n-gi>
        <n-card size="small">
          <template v-if="passRate !== null">
            <n-statistic label="AI 接口用例通过率" :value="passRate" suffix="%" />
            <div style="margin-top:8px"><n-progress type="line" :percentage="passRate" :show-indicator="false" status="success" /></div>
          </template>
          <template v-else>
            <div class="kf-muted" style="font-size:13px">AI 接口用例通过率</div>
            <div style="font-size:24px;font-weight:600;margin:4px 0;color:#94a3b8">—</div>
            <div class="kf-muted">暂无测试批次</div>
          </template>
        </n-card>
      </n-gi>
      <n-gi>
        <n-card size="small">
          <n-statistic label="待排查失败运行" :value="failedBuildsCount" :value-style="failedBuildsCount ? { color: '#e11d48' } : undefined" />
          <template #footer><span class="kf-muted">累计 {{ builds.length }} 次构建 · 运行中 {{ builds.filter(b => b.status === 'running').length }}</span></template>
        </n-card>
      </n-gi>
    </n-grid>

    <!-- 行动队列 + 近期定时与部署 -->
    <n-grid :cols="2" :x-gap="14" style="margin-bottom:16px">
      <n-gi>
        <n-card size="small">
          <template #header>
            <div class="kf-flex" style="justify-content:space-between;width:100%">
              <b>异常与活跃运行（行动队列）</b>
              <n-button size="tiny" text type="primary" @click="router.push('/builds')">全部运行 →</n-button>
            </div>
          </template>
          <div v-if="actionQueue.length" class="queue-list">
            <div v-for="item in actionQueue" :key="item.id" class="queue-row" @click="openQueueItem(item)">
              <div class="kf-flex" style="min-width:0;flex:1">
                <n-tag size="small" :bordered="false" :type="statusType[item.status] || 'info'">{{ statusText[item.status] || item.status }}</n-tag>
                <span class="queue-name">{{ item.pipeline_name || item.name || '工作流运行' }}</span>
                <span class="kf-muted kf-mono" style="font-size:11px">#{{ String(item.id).slice(0, 8) }}</span>
              </div>
              <n-button size="tiny" text type="primary">查看 →</n-button>
            </div>
          </div>
          <n-empty v-else description="暂无运行记录" size="small" />
        </n-card>
      </n-gi>

      <n-gi>
        <n-card size="small">
          <template #header>
            <div class="kf-flex" style="justify-content:space-between;width:100%">
              <b>近期定时预告 & 最新部署</b>
              <div class="kf-flex">
                <n-button size="tiny" text type="primary" @click="router.push('/scheduler')">调度中心</n-button>
                <n-button size="tiny" text type="primary" @click="router.push('/deployments')">部署矩阵 →</n-button>
              </div>
            </div>
          </template>

          <div v-if="schedules.length" class="sched-strip">
            <div v-for="sc in schedules.slice(0, 2)" :key="sc.id" class="sched-item">
              <span class="sched-name">⏱ {{ sc.name || sc.pipeline_name }}</span>
              <span class="kf-mono kf-muted" style="font-size:11px">{{ sc.cron || sc.cron_expr }}</span>
            </div>
          </div>

          <div v-if="deployments.length" class="dep-list">
            <div v-for="d in deployments.slice(0, 4)" :key="d.id" class="dep-row">
              <div>
                <b>{{ d.project_name }}</b> · <span class="kf-mono" style="color:#2563eb">{{ d.env_name }}</span>
                <div class="kf-muted" style="font-size:11px">{{ d.version || String(d.id).slice(0, 8) }} · {{ toLocal(d.at) }}</div>
              </div>
              <div class="kf-flex">
                <n-tag size="tiny" :bordered="false" :type="d.status === 'succeeded' ? 'success' : d.status === 'failed' ? 'error' : 'info'">
                  {{ d.strategy || statusText[d.status] || d.status }}
                </n-tag>
                <n-tag v-if="d.rollback_of" size="tiny" :bordered="false" type="warning">回滚</n-tag>
              </div>
            </div>
          </div>
          <n-empty v-else description="暂无部署记录" size="small" />
        </n-card>
      </n-gi>
    </n-grid>

    <!-- 最近构建记录表 -->
    <n-card size="small">
      <template #header>
        <div class="kf-flex" style="justify-content:space-between;width:100%">
          <div class="kf-flex"><b>最近构建</b><n-tag size="small" :bordered="false" type="success">实时执行</n-tag></div>
          <n-button size="tiny" text type="primary" @click="router.push('/builds')">查看全部 →</n-button>
        </div>
      </template>
      <KfTable :columns="columns" :data="rows" clickable @row-click="(r: any) => openQueueItem(r)">
        <template #cell-id="{ row }"><span class="kf-mono">{{ String(row.id).slice(0, 8) }}…</span></template>
        <template #cell-status="{ row }">
          <n-tag size="small" :bordered="false" :type="statusType[row.status] || 'info'">{{ statusText[row.status] || row.status }}</n-tag>
        </template>
        <template #cell-started_at="{ row }">
          <span :title="timeAgo(row.started_at)">{{ toLocal(row.started_at) }}</span>
        </template>
      </KfTable>
    </n-card>
  </div>
</template>

<style scoped>
.approval-banner { display: flex; align-items: center; justify-content: space-between; gap: 12px; flex-wrap: wrap; padding: 12px 16px; border-radius: 12px; background: #fffbeb; border: 1px solid #fcd34d; margin-bottom: 16px; }
.approval-title { font-size: 14px; font-weight: 700; color: #92400e; display: flex; align-items: center; gap: 8px; }
.approval-sub { font-size: 12px; color: #b45309; margin-top: 3px; }
.queue-list { display: flex; flex-direction: column; }
.queue-row { display: flex; align-items: center; justify-content: space-between; gap: 8px; padding: 8px 4px; border-bottom: 1px solid var(--kf-border, #f1f5f9); cursor: pointer; }
.queue-row:last-child { border-bottom: none; }
.queue-row:hover { background: var(--kf-surface-soft, #f8fafc); }
.queue-name { font-size: 13px; font-weight: 500; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
.sched-strip { display: flex; flex-direction: column; gap: 6px; margin-bottom: 10px; padding-bottom: 10px; border-bottom: 1px dashed var(--kf-border, #e2e8f0); }
.sched-item { display: flex; align-items: center; justify-content: space-between; font-size: 12px; }
.sched-name { font-weight: 500; }
.dep-list { display: flex; flex-direction: column; gap: 8px; }
.dep-row { display: flex; align-items: center; justify-content: space-between; gap: 8px; padding: 8px 10px; border-radius: 8px; background: var(--kf-surface-soft, #f8fafc); border: 1px solid var(--kf-border, #e2e8f0); font-size: 12px; }
:global(html.kf-dark) .approval-banner { background: rgba(245, 158, 11, 0.14); border-color: rgba(245, 158, 11, 0.35); }
:global(html.kf-dark) .approval-title { color: #fcd34d; }
:global(html.kf-dark) .approval-sub { color: #fde68a; }
</style>
