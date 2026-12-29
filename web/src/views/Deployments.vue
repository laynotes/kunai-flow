<script setup lang="ts">
import { computed, onMounted, onUnmounted, ref } from 'vue'
import { useDialog, useMessage } from 'naive-ui'
import KfTable from '@/components/KfTable.vue'
import { api, errMsg } from '@/api'
import { confirmDialog } from '@/confirm'
import { session } from '@/store'
import { toLocal } from '@/time'

const message = useMessage()
const dialog = useDialog()
const deps = ref<any[]>([])
const envs = ref<any[]>([])
const builds = ref<any[]>([])
const viewMode = ref<'matrix' | 'cards'>('matrix')
const showNew = ref(false)
const showEnv = ref(false)
const showHealth = ref(false)
const showRollbackDiff = ref(false)
const rollbackTarget = ref<any>(null)
const current = ref<any>(null)
const newBuildId = ref<string | null>(null)
const newEnvId = ref<string | null>(null)
const envForm = ref({ project_id: '', name: 'staging', env_type: 'staging', base_url: '', target_server: '', services: '', require_approval: false })
const editEnvId = ref<string | null>(null)

const statusType: Record<string, 'success' | 'error' | 'info' | 'primary' | 'warning'> = {
  queued: 'info', running: 'primary', succeeded: 'success', failed: 'error', canceled: 'warning', awaiting_approval: 'warning'
}
const statusText: Record<string, string> = {
  queued: '排队中', running: '运行中', succeeded: '成功', failed: '失败', canceled: '已取消', awaiting_approval: '待审批'
}
const columns = [
  { title: '部署 ID', key: 'shortId', width: 90 },
  { title: '项目', key: 'projectName', width: 150 },
  { title: '环境', key: 'environment', width: 110 },
  { title: '构建', key: 'shortBuild', width: 90 },
  { title: '策略', key: 'strategy', width: 100 },
  { title: '状态', key: 'status', width: 100 },
  { title: '回滚标记', key: 'rollbackOf', width: 110 },
  { title: '执行人', key: 'deployedBy', width: 140 },
  { title: '时间', key: 'at', width: 180 },
  { title: '操作', key: 'op', width: 270 }
]
let timer: number | undefined
async function load() {
  const [d, e, b] = await Promise.all([api.get('/deployments'), api.get('/environments'), api.get('/builds')])
  deps.value = d; envs.value = e
  builds.value = b.filter((x: any) => x.status === 'succeeded')
  if (!newEnvId.value && e[0]) newEnvId.value = e[0].id
  if (!newBuildId.value && newEnvId.value) { const lb = latestBuildForEnv(newEnvId.value); if (lb) newBuildId.value = lb.id }
  if (!newBuildId.value && builds.value[0]) newBuildId.value = builds.value[0].id
  if (!envForm.value.project_id && envs.value[0]) envForm.value.project_id = envs.value[0].project_id
}

const envCards = computed(() => envs.value.map(e => {
  const list = deps.value.filter(d => d.environment_id === e.id)
  const latest = list.find(d => d.status === 'succeeded') || list[0] || null
  const prev = list.filter(d => d.status === 'succeeded' && d.id !== latest?.id)[0] || null
  const b = latest ? builds.value.find(x => x.id === latest.build_id) : null
  return { env: e, latest, prev, branch: b?.branch || '-', history: list.slice(0, 3) }
}))

// Service × Environment Matrix (test / staging / prod)
const matrixRows = computed(() => {
  const byProj = new Map<string, { key: string; projectId: string; projectName: string; missingProject: boolean; cells: Record<string, any[]> }>()
  for (const card of envCards.value) {
    const pid = card.env.project_id || ''
    const pname = card.env.project_name || ''
    const key = pid || pname || '__deleted__'
    if (!byProj.has(key)) {
      byProj.set(key, { key, projectId: pid, projectName: pname || '已删除项目', missingProject: !pname, cells: { test: [], staging: [], prod: [] } })
    }
    const bucket = ['test', 'staging', 'prod'].includes(card.env.env_type) ? card.env.env_type : 'test'
    byProj.get(key)!.cells[bucket].push(card)
  }
  return [...byProj.values()]
})

function openNewEnvFor(projectId: string, envType: string) {
  editEnvId.value = null
  envForm.value = { project_id: projectId, name: envType, env_type: envType, base_url: '', target_server: '', services: '', require_approval: envType === 'prod' }
  showEnv.value = true
}

const rollbackPrevDep = computed(() => {
  const d = rollbackTarget.value
  if (!d) return null
  return deps.value.find(x => x.environment_id === d.environment_id && x.status === 'succeeded' && x.id !== d.id) || null
})

function latestBuildForEnv(envId: string | null) {
  const env = envs.value.find((e: any) => e.id === envId)
  if (!env) return null
  return builds.value.find((b: any) => b.project_id === env.project_id) || null
}
function latestDeploymentForEnv(envId: string | null) {
  return deps.value.find((d: any) => d.environment_id === envId && d.status === 'succeeded') || null
}
function onEnvChange(envId: string) {
  newEnvId.value = envId
  const lb = latestBuildForEnv(envId)
  if (lb) newBuildId.value = lb.id
}
function deployToEnv(envId: string) {
  onEnvChange(envId)
  showNew.value = true
}
function openNewDeploy() {
  if (newEnvId.value) onEnvChange(newEnvId.value)
  showNew.value = true
}

onMounted(() => { load(); timer = window.setInterval(load, 4000) })
onUnmounted(() => { if (timer) clearInterval(timer) })

async function createDep() {
  if (!newBuildId.value || !newEnvId.value) return message.warning('请选择构建与环境')
  try {
    await api.post('/deployments', { build_id: newBuildId.value, environment_id: newEnvId.value, strategy: 'rolling' })
    showNew.value = false
    message.success('部署已发起')
    load()
  } catch (e) { message.error(errMsg(e)) }
}
function openNewEnv() {
  editEnvId.value = null
  envForm.value = { project_id: envs.value[0]?.project_id || '', name: '', env_type: 'test', base_url: '', target_server: '', services: '', require_approval: false }
  showEnv.value = true
}
function openEditEnv(env: any) {
  editEnvId.value = env.id
  const cfg = env.config || {}
  envForm.value = {
    project_id: env.project_id || '', name: env.name, env_type: env.env_type,
    base_url: cfg.base_url || '', target_server: cfg.target_server || '',
    services: Array.isArray(cfg.services) ? cfg.services.join(',') : '', require_approval: !!cfg.require_approval
  }
  showEnv.value = true
}
async function createEnv() {
  try {
    const body = {
      project_id: envForm.value.project_id, name: envForm.value.name, env_type: envForm.value.env_type,
      config: { base_url: envForm.value.base_url, target_server: envForm.value.target_server, services: envForm.value.services.split(',').map(s => s.trim()).filter(Boolean), require_approval: envForm.value.require_approval }
    }
    if (editEnvId.value) { await api.put(`/environments/${editEnvId.value}`, body); message.success('环境已更新') }
    else { await api.post('/environments', body); message.success('环境已创建') }
    showEnv.value = false
    load()
  } catch (e) { message.error(errMsg(e)) }
}
async function deleteEnv(env: any) {
  if (!await confirmDialog(dialog, { title: '删除环境', content: `确认删除环境「${env.name}」（项目：${env.project_name || '已删除项目'}）？历史部署记录保留。`, positiveText: '确认删除', negativeText: '取消' })) return
  try {
    await api.del(`/environments/${env.id}`)
    message.success('环境已删除')
    load()
  } catch (e: any) { if (e?.response || e?.message) message.error(errMsg(e)) }
}
async function approve(d: any, ok: boolean) {
  try { await api.post(`/deployments/${d.id}/approve`, { approve: ok }); message.success(ok ? '已批准执行' : '已拒绝'); load() }
  catch (e) { message.error(errMsg(e)) }
}
function rollback(d: any) {
  rollbackTarget.value = d
  showRollbackDiff.value = true
}
async function confirmRollback() {
  if (!rollbackTarget.value) return
  try {
    await api.post(`/deployments/${rollbackTarget.value.id}/rollback`)
    showRollbackDiff.value = false
    message.success('回滚任务已下发并写入审计日志')
    load()
  } catch (e: any) { if (e?.response || e?.message) message.error(errMsg(e)) }
}
function showHealthOf(d: any) { current.value = d; showHealth.value = true }
</script>

<template>
  <div class="kf-page">
    <div class="kf-head">
      <div><h1 class="kf-title">部署与回滚</h1></div>
      <div class="kf-flex">
        <n-button-group size="small">
          <n-button :type="viewMode === 'matrix' ? 'primary' : 'default'" @click="viewMode = 'matrix'">环境矩阵</n-button>
          <n-button :type="viewMode === 'cards' ? 'primary' : 'default'" @click="viewMode = 'cards'">卡片视图</n-button>
        </n-button-group>
        <n-button size="small" @click="openNewEnv">新建环境</n-button>
        <n-button size="small" type="primary" @click="openNewDeploy">发起部署</n-button>
      </div>
    </div>

    <!-- Service x Environment Matrix View -->
    <n-card v-if="viewMode === 'matrix'" size="small" style="margin-bottom:14px">
      <div v-if="matrixRows.length" class="matrix-wrap">
        <div class="matrix-head">
          <div>服务 / 项目</div>
          <div><n-tag size="small" :bordered="false" type="success">TEST 测试环境</n-tag></div>
          <div><n-tag size="small" :bordered="false" type="warning">STAGING 预发环境</n-tag></div>
          <div><n-tag size="small" :bordered="false" type="error">PROD 生产环境</n-tag></div>
        </div>
        <div v-for="row in matrixRows" :key="row.key" class="matrix-row">
          <div class="matrix-svc">
            <b :class="{ 'kf-muted': row.missingProject }">{{ row.projectName }}</b>
            <span class="kf-muted kf-num">{{ Object.values(row.cells).flat().length }} 个环境</span>
          </div>
          <div v-for="envKey in ['test', 'staging', 'prod']" :key="envKey" class="matrix-cell">
            <template v-if="row.cells[envKey].length">
              <div v-for="c in row.cells[envKey]" :key="c.env.id" class="matrix-card">
                <div class="kf-flex" style="justify-content:space-between">
                  <b style="font-size:13px">{{ c.env.name }}</b>
                  <n-tag v-if="c.latest" size="tiny" :bordered="false" :type="statusType[c.latest.status] || 'info'">{{ statusText[c.latest.status] || c.latest.status }}</n-tag>
                </div>
                <template v-if="c.latest">
                  <div class="kf-mono" style="margin-top:4px;color:var(--kf-primary);font-weight:600">构建 #{{ c.latest.build_id.slice(0, 8) }}</div>
                  <div class="kf-muted" style="margin-top:2px">{{ c.branch }} · {{ c.latest.deployedBy }} · {{ toLocal(c.latest.at) }}</div>
                </template>
                <div v-else class="kf-muted" style="margin:4px 0">尚未部署</div>
                <div class="kf-flex" style="margin-top:6px;gap:4px">
                  <n-button size="tiny" type="primary" secondary @click="deployToEnv(c.env.id)">部署</n-button>
                  <n-button v-if="c.latest" size="tiny" type="warning" secondary @click="rollback(c.latest)">回滚 Diff</n-button>
                  <n-button size="tiny" quaternary @click="openEditEnv(c.env)">编辑</n-button>
                </div>
              </div>
            </template>
            <button v-else type="button" class="matrix-empty" @click="openNewEnvFor(row.projectId, envKey)">
              + 配置 {{ envKey.toUpperCase() }}
            </button>
          </div>
        </div>
      </div>
      <n-empty v-else description="暂无部署环境，点击右上角「新建环境」" size="small" class="kf-empty-compact" />
    </n-card>

    <!-- Classic Env Cards View -->
    <div v-else class="env-grid">
      <div v-for="c in envCards" :key="c.env.id" class="env-card">
        <div class="kf-flex" style="justify-content:space-between;margin-bottom:10px">
          <b style="font-size:15px"><span :style="{ color: c.env.project_name ? undefined : 'var(--kf-muted)' }">{{ c.env.project_name || '已删除项目' }}</span> · {{ c.env.name }}</b>
          <n-tag size="small" :bordered="false" :type="c.env.env_type === 'prod' ? 'error' : c.env.env_type === 'staging' ? 'warning' : 'success'">{{ c.env.env_type }}</n-tag>
        </div>
        <template v-if="c.latest">
          <div class="kf-muted">当前部署构建：<b class="kf-mono">{{ c.latest.build_id.slice(0, 8) }}</b></div>
          <div class="kf-muted" style="margin-top:4px">分支：{{ c.branch }} · {{ c.latest.deployedBy }}</div>
          <div class="kf-muted" style="margin-top:4px">时间：{{ toLocal(c.latest.at) }}</div>
          <div class="kf-flex" style="margin-top:8px">
            <n-tag size="tiny" :bordered="false" :type="statusType[c.latest.status] || 'info'">{{ statusText[c.latest.status] || c.latest.status }}</n-tag>
            <span v-if="c.latest.rollbackOf" class="kf-muted">（回滚部署）</span>
          </div>
        </template>
        <div v-else class="kf-muted" style="padding:12px 0">尚未有部署记录</div>
        <div class="kf-flex" style="margin-top:6px;gap:6px">
          <n-tag v-if="c.env.config?.base_url" size="tiny" :bordered="false" type="info">健康检查 {{ c.env.config.base_url }}</n-tag>
          <n-tag v-if="c.env.config?.target_server" size="tiny" :bordered="false">目标机 {{ c.env.config.target_server }}</n-tag>
          <n-tag v-if="c.env.config?.require_approval" size="tiny" :bordered="false" type="warning">需审批</n-tag>
        </div>
        <div class="kf-flex" style="margin-top:12px">
          <n-button size="small" type="primary" secondary @click="deployToEnv(c.env.id)">部署到此环境</n-button>
          <n-button v-if="c.latest" size="small" @click="rollback(c.latest)">回滚 Diff</n-button>
          <n-button size="small" quaternary @click="openEditEnv(c.env)">编辑</n-button>
          <n-button size="small" text type="error" @click="deleteEnv(c.env)">删除</n-button>
        </div>
      </div>
    </div>

    <n-card size="small">
      <KfTable :columns="columns" :data="deps.map(d => ({ ...d, shortId: d.id.slice(0, 8), shortBuild: d.build_id.slice(0, 8), at: toLocal(d.at) }))">
        <template #cell-environment="{ row }">
          <n-tag size="small" :bordered="false" :type="row.environment === 'prod' ? 'error' : row.environment === 'staging' ? 'warning' : 'success'">{{ row.env_name }} ({{ row.environment }})</n-tag>
        </template>
        <template #cell-status="{ row }"><n-tag size="small" :bordered="false" :type="statusType[row.status] || 'info'">{{ statusText[row.status] || row.status }}</n-tag></template>
        <template #cell-rollbackOf="{ row }">
          <n-tag v-if="row.rollbackOf" size="small" :bordered="false" type="warning">回滚</n-tag><span v-else class="kf-muted">—</span>
        </template>
        <template #cell-op="{ row }">
          <div class="kf-flex" style="gap:4px">
            <template v-if="row.status === 'awaiting_approval' && session.role === 'admin'">
              <n-button size="tiny" text type="success" @click="approve(row, true)">批准</n-button>
              <n-button size="tiny" text type="error" @click="approve(row, false)">拒绝</n-button>
            </template>
            <n-button size="tiny" text type="primary" @click="showHealthOf(row)">详情/健康</n-button>
            <n-button size="tiny" text type="warning" @click="rollback(row)">一键回滚</n-button>
          </div>
        </template>
      </KfTable>
    </n-card>

    <!-- Rollback Version Diff Confirmation Modal -->
    <n-modal v-model:show="showRollbackDiff" style="width:540px">
      <n-card title="版本回滚差异确认" :bordered="false" size="small">
        <template v-if="rollbackTarget">
          <div class="kf-muted" style="margin-bottom:12px">
            目标：<b>{{ rollbackTarget.projectName || '当前项目' }}</b> · <span class="kf-mono">{{ rollbackTarget.env_name }}</span>（操作将写入审计日志）
          </div>
          <div class="diff-grid">
            <div class="diff-box cur">
              <div class="diff-label">当前版本（将被替换）</div>
              <div class="kf-mono" style="font-weight:700;font-size:14px">#{{ rollbackTarget.build_id.slice(0, 8) }}</div>
              <div class="kf-muted" style="margin-top:4px">{{ rollbackTarget.deployedBy }} · {{ toLocal(rollbackTarget.at) }}</div>
            </div>
            <div class="diff-box prev">
              <div class="diff-label">回滚目标稳定版</div>
              <div class="kf-mono" style="font-weight:700;font-size:14px">
                {{ rollbackPrevDep ? '#' + rollbackPrevDep.build_id.slice(0, 8) : '上一成功构建' }}
              </div>
              <div class="kf-muted" style="margin-top:4px">
                {{ rollbackPrevDep ? `${rollbackPrevDep.deployedBy} · ${toLocal(rollbackPrevDep.at)}` : '由后端自动定位最近一次历史稳定包' }}
              </div>
            </div>
          </div>
        </template>
        <template #footer>
          <div class="kf-flex" style="justify-content:flex-end">
            <n-button size="small" @click="showRollbackDiff = false">取消</n-button>
            <n-button size="small" type="warning" @click="confirmRollback">确认执行回滚</n-button>
          </div>
        </template>
      </n-card>
    </n-modal>

    <n-modal v-model:show="showNew" style="width:460px">
      <n-card title="发起部署" :bordered="false" size="small">
        <n-form label-placement="top" size="small">
          <n-form-item label="成功构建"><n-select v-model:value="newBuildId" :options="builds.map(b => ({ label: `${b.project_name} · ${b.branch} · ${b.id.slice(0,8)}`, value: b.id }))" /></n-form-item>
          <n-form-item label="目标环境"><n-select :value="newEnvId" :options="envs.map(e => ({ label: `${e.project_name} · ${e.name} (${e.env_type})`, value: e.id }))" @update:value="onEnvChange" /></n-form-item>
          <n-alert v-if="newEnvId" type="info" :bordered="false" style="margin-bottom:12px">
            <div>当前线上版本：<b class="kf-mono">{{ (latestDeploymentForEnv(newEnvId)?.build_id || '—').slice(0, 8) }}</b></div>
            <div style="margin-top:4px">待部署版本：<b class="kf-mono">{{ (newBuildId || '—').slice(0, 8) }}</b>（{{ builds.find(b => b.id === newBuildId)?.branch || '-' }}）</div>
          </n-alert>
        </n-form>
        <template #footer><div class="kf-flex" style="justify-content:flex-end">
          <n-button size="small" @click="showNew = false">取消</n-button><n-button size="small" type="primary" @click="createDep">部署</n-button>
        </div></template>
      </n-card>
    </n-modal>

    <n-modal v-model:show="showEnv" style="width:520px">
      <n-card :title="editEnvId ? '编辑环境' : '新建部署环境'" :bordered="false" size="small">
        <n-form label-width="110" size="small">
          <n-form-item label="所属项目"><n-input v-model:value="envForm.project_id" placeholder="项目 ID（可从项目页复制）" /></n-form-item>
          <n-form-item label="环境名称"><n-input v-model:value="envForm.name" /></n-form-item>
          <n-form-item label="环境类型"><n-select v-model:value="envForm.env_type" :options="[{label:'test',value:'test'},{label:'staging',value:'staging'},{label:'prod',value:'prod'}]" /></n-form-item>
          <n-form-item label="健康检查 URL"><n-input v-model:value="envForm.base_url" placeholder="http://目标机:端口/health" /></n-form-item>
          <n-form-item label="远端目标机"><n-input v-model:value="envForm.target_server" placeholder="IP 或主机名（用 check_server 时填）" /></n-form-item>
          <n-form-item label="systemd 服务"><n-input v-model:value="envForm.services" placeholder="逗号分隔，如 app,nginx" /></n-form-item>
          <n-form-item label="强制审批门禁"><n-switch v-model:value="envForm.require_approval" /></n-form-item>
        </n-form>
        <template #footer><div class="kf-flex" style="justify-content:flex-end">
          <n-button size="small" @click="showEnv = false">取消</n-button><n-button size="small" type="primary" @click="createEnv">{{ editEnvId ? '保存' : '创建' }}</n-button>
        </div></template>
      </n-card>
    </n-modal>

    <n-modal v-model:show="showHealth" style="width:600px">
      <n-card title="部署详情与健康探测" :bordered="false" size="small">
        <template v-if="current">
          <n-descriptions :column="2" size="small" bordered label-width="100">
            <n-descriptions-item label="部署">{{ current.id.slice(0, 8) }}</n-descriptions-item>
            <n-descriptions-item label="状态">{{ current.status }}</n-descriptions-item>
            <n-descriptions-item label="批准人">{{ current.approved_by || '—' }}</n-descriptions-item>
            <n-descriptions-item label="执行人">{{ current.deployedBy }}</n-descriptions-item>
          </n-descriptions>
          <div v-if="current.error" style="color:var(--kf-danger-ink);margin-top:12px">错误：{{ current.error }}</div>
          <pre class="kf-log" style="margin-top:12px">{{ JSON.stringify(current.health, null, 2) }}</pre>
        </template>
      </n-card>
    </n-modal>
  </div>
</template>

<style scoped>
.env-grid { display: grid; grid-template-columns: repeat(auto-fill, minmax(290px, 1fr)); gap: 14px; margin-bottom: 18px; }
.env-card { background: var(--kf-surface); border: 1px solid var(--kf-border); border-radius: var(--kf-radius); padding: 14px 16px; }
.matrix-wrap { display: flex; flex-direction: column; gap: 8px; overflow-x: auto; }
.matrix-head, .matrix-row { display: grid; grid-template-columns: 164px repeat(3, minmax(200px, 1fr)); gap: 10px; align-items: stretch; }
.matrix-head { font-size: 12px; font-weight: 600; color: var(--kf-muted); padding: 0 4px 6px; border-bottom: 1px solid var(--kf-border); }
.matrix-svc { background: var(--kf-surface-soft); border: 1px solid var(--kf-border); border-radius: var(--kf-radius-sm); padding: 9px 12px; display: flex; flex-direction: column; justify-content: center; gap: 2px; font-size: 13px; }
.matrix-cell { display: flex; flex-direction: column; gap: 6px; }
.matrix-card { background: var(--kf-surface); border: 1px solid var(--kf-border); border-radius: var(--kf-radius-sm); padding: 8px 11px; transition: border-color .15s; }
.matrix-card:hover { border-color: var(--kf-primary-border); }
.matrix-empty { width: 100%; border: 1px dashed var(--kf-border); border-radius: var(--kf-radius-sm); background: transparent; color: var(--kf-muted); font-size: 11.5px; display: flex; align-items: center; justify-content: center; min-height: 46px; cursor: pointer; transition: border-color .14s, color .14s, background-color .14s; }
.matrix-empty:hover { border-color: var(--kf-primary-border); color: var(--kf-primary); background: var(--kf-primary-soft); }
.diff-grid { display: grid; grid-template-columns: 1fr 1fr; gap: 12px; }
.diff-box { padding: 12px; border-radius: var(--kf-radius-sm); border: 1px solid var(--kf-border); }
.diff-box.cur { background: var(--kf-danger-bg); border-color: var(--kf-danger-border); }
.diff-box.prev { background: var(--kf-success-bg); border-color: var(--kf-success-border); }
.diff-label { font-size: 11px; font-weight: 600; color: var(--kf-muted); margin-bottom: 6px; }
</style>
