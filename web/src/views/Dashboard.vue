<script setup lang="ts">
import { computed, onMounted, ref } from 'vue'
import { useRouter } from 'vue-router'
import KfTable from '@/components/KfTable.vue'
import { api } from '@/api'
import { toLocal, timeAgo } from '@/time'

const router = useRouter()
const builds = ref<any[]>([])
const pipelines = ref<any[]>([])
const deployments = ref<any[]>([])
const testRuns = ref<any[]>([])
const pendingApprovals = ref<any[]>([])
const myApprovalCount = computed(() => pendingApprovals.value.filter((p: any) => p.can_approve).length)

const statusType: Record<string, 'success' | 'error' | 'info' | 'primary' | 'warning'> = {
  queued: 'info', running: 'primary', succeeded: 'success', failed: 'error', canceled: 'warning', awaiting_approval: 'warning', waiting_approval: 'warning'
}
const statusText: Record<string, string> = {
  queued: '排队中', running: '运行中', succeeded: '成功', failed: '失败', canceled: '已取消', awaiting_approval: '待审批', waiting_approval: '待审批'
}

const passRate = computed<number | null>(() => {
  const t = testRuns.value.reduce((a, r) => a + (r.total || 0), 0)
  const p = testRuns.value.reduce((a, r) => a + (r.passed || 0), 0)
  return t ? Math.round(p / t * 100) : null
})

const columns = [
  { title: '构建', key: 'id', width: 230 },
  { title: '项目', key: 'project_name', width: 160 },
  { title: '流水线', key: 'pipeline_name' },
  { title: '执行位置', key: 'targetLabel', width: 180 },
  { title: '分支', key: 'branch', width: 120 },
  { title: '状态', key: 'status', width: 90 },
  { title: '触发人', key: 'trigger_by', width: 150 },
  { title: '开始时间', key: 'started_at', width: 180 }
]
const rows = computed(() => builds.value.map(b => {
  const pl = pipelines.value.find(p => p.id === b.pipeline_id)
  const tk = pl?.target_kind || b.target_kind || ''
  const targetLabel = tk === 'local' ? '本机' : tk === 'docker' ? 'Docker 容器' : tk === 'remote' ? `异机 · ${pl?.target_server || ''}` : '—'
  return {
    ...b,
    pipeline_name: b.pipeline_name || pl?.name || '已删除的流水线',
    project_name: b.project_name || '已删除项目',
    targetLabel
  }
}))

async function load() {
  try {
    const [b, p, d, tr, pa] = await Promise.all([api.get('/builds'), api.get('/pipelines'), api.get('/deployments'), api.get('/test-runs'), api.get('/approvals/pending')])
    builds.value = b; pipelines.value = p; deployments.value = d; testRuns.value = tr; pendingApprovals.value = pa || []
  } catch { /* keep old data */ }
}
onMounted(load)
</script>

<template>
  <div class="kf-page">
    <div class="kf-head">
      <div><h1 class="kf-title">交付概览</h1><div class="kf-sub">本机 / 异机 / Docker 打包 · AI 生成确定性 API 用例 · 健康检查与一键回滚</div></div>
      <n-button type="primary" @click="router.push('/pipelines')">触发构建</n-button>
    </div>

    <n-alert v-if="pendingApprovals.length" type="warning" :show-icon="true" style="margin-bottom:14px"
      :title="myApprovalCount ? `有 ${pendingApprovals.length} 个构建停在人工审批节点，其中 ${myApprovalCount} 个需要你审批` : `有 ${pendingApprovals.length} 个构建停在人工审批节点，等待对应审批人处理`">
      <n-button size="small" type="primary" @click="router.push('/builds')">前往处理</n-button>
    </n-alert>

    <n-grid :cols="4" :x-gap="14" style="margin-bottom:16px">
      <n-gi><n-card size="small"><n-statistic label="累计构建" :value="builds.length" />
        <template #footer><span class="kf-muted">成功 {{ builds.filter(b => b.status === 'succeeded').length }} · 失败 {{ builds.filter(b => b.status === 'failed').length }} · 运行中 {{ builds.filter(b => b.status === 'running').length }}</span></template></n-card></n-gi>
      <n-gi><n-card size="small">
        <template v-if="passRate !== null">
          <n-statistic label="API 用例通过率" :value="passRate" suffix="%" />
          <div style="margin-top:8px"><n-progress type="line" :percentage="passRate" :show-indicator="false" status="success" /></div>
        </template>
        <template v-else>
          <div class="kf-muted" style="font-size:13px">API 用例通过率</div>
          <div style="font-size:26px;font-weight:600;margin:4px 0;color:#94a3b8">—</div>
          <div class="kf-muted">暂无测试批次</div>
        </template>
      </n-card></n-gi>
      <n-gi><n-card size="small"><n-statistic label="活跃流水线" :value="pipelines.filter(p => p.enabled).length" />
        <template #footer><span class="kf-muted">{{ pipelines.length }} 条已配置</span></template></n-card></n-gi>
      <n-gi><n-card size="small"><n-statistic label="部署记录" :value="deployments.length" />
        <template #footer><span class="kf-muted">回滚 {{ deployments.filter(d => d.rollback_of).length }} 次</span></template></n-card></n-gi>
    </n-grid>

    <n-card size="small" style="margin-bottom:16px">
      <template #header><div class="kf-flex" style="justify-content:space-between;width:100%">
        <div class="kf-flex"><b>最近构建</b><n-tag size="small" :bordered="false" type="success">真实执行</n-tag></div>
        <n-button size="tiny" text type="primary" @click="router.push('/builds')">查看全部 →</n-button>
      </div></template>
      <KfTable :columns="columns" :data="rows" clickable @row-click="(r: any) => router.push('/builds?id=' + r.id)">
        <template #cell-id="{ row }"><span class="kf-mono">{{ String(row.id).slice(0, 8) }}…</span></template>
        <template #cell-status="{ row }">
          <n-tag size="small" :bordered="false" :type="statusType[row.status] || 'info'">{{ statusText[row.status] || row.status }}</n-tag>
        </template>
        <template #cell-started_at="{ row }">
          <span :title="timeAgo(row.started_at)">{{ toLocal(row.started_at) }}</span>
        </template>
      </KfTable>
    </n-card>

    <n-grid :cols="2" :x-gap="14">
      <n-gi><n-card size="small" title="最近部署">
        <n-timeline v-if="deployments.length">
          <n-timeline-item v-for="d in deployments.slice(0, 6)" :key="d.id" :time="toLocal(d.at)"
            :type="d.status === 'succeeded' ? 'success' : d.status === 'failed' ? 'error' : 'default'" :title="`${d.project_name} · ${d.env_name} · ${statusText[d.status] || d.status}`">
            <div class="kf-flex"><n-tag size="small" :bordered="false">{{ d.strategy }}</n-tag>
              <n-tag v-if="d.rollback_of" size="small" :bordered="false" type="warning">回滚部署</n-tag></div>
          </n-timeline-item>
        </n-timeline>
        <n-empty v-else description="暂无部署记录" size="small" />
      </n-card></n-gi>
      <n-gi><n-card size="small" title="平台能力">
        <n-descriptions :column="1" size="small" bordered label-width="90">
          <n-descriptions-item label="模型层">KunAIProxy · /v1/chat/completions（生成确定性 API 用例）</n-descriptions-item>
          <n-descriptions-item label="异机执行">KunTerminal MCP · exec_command / run_action / check_server</n-descriptions-item>
          <n-descriptions-item label="本机执行">控制面子进程 · 实时流式日志（SSE）</n-descriptions-item>
          <n-descriptions-item label="容器隔离">Docker Executor（需控制面机器安装 Docker）</n-descriptions-item>
          <n-descriptions-item label="团队权限">RBAC 三档角色 · 多租户隔离 · 审批门禁 · 全量审计</n-descriptions-item>
        </n-descriptions>
      </n-card></n-gi>
    </n-grid>
  </div>
</template>
