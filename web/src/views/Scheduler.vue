<script setup lang="ts">
import { computed, onMounted, onUnmounted, ref, watch } from 'vue'
import { useRouter } from 'vue-router'
import { useDialog, useMessage } from 'naive-ui'
import { Clock, Play, ListChecks } from 'lucide-vue-next'
import KfTable from '@/components/common/KfTable.vue'
import { api, errMsg } from '@/api'
import { confirmDialog } from '@/confirm'
import { session } from '@/store'
import { toLocal, timeAgo } from '@/time'

const router = useRouter()
const message = useMessage()
const dialog = useDialog()

const tab = ref('jobs')
const jobs = ref<any[]>([])
const runs = ref<any[]>([])
const pipelines = ref<any[]>([])
const tokens = ref<any[]>([])

// Cron 编辑弹窗
const showJob = ref(false)
const editJobId = ref<string | null>(null)
const jobForm = ref<any>({ name: '', job_type: 'pipeline', pipeline_id: null, branch: 'main', script: '', paramsText: '', cron_expr: '0 2 * * *', enabled: true })

const cronPresets = [
  { label: '每分钟', value: '*/1 * * * *' },
  { label: '每 5 分钟', value: '*/5 * * * *' },
  { label: '每小时', value: '0 * * * *' },
  { label: '每天 02:00', value: '0 2 * * *' },
  { label: '工作日 09:00', value: '0 9 * * 1-5' }
]

const cronVisualMode = ref<'daily' | 'weekly' | 'interval'>('daily')
const cronHour = ref(2)
const cronMinute = ref(0)
const cronWeekdays = ref<number[]>([1, 2, 3, 4, 5])
const cronIntervalHours = ref(4)
const weekdayOpts = [
  { v: 1, l: '周一' }, { v: 2, l: '周二' }, { v: 3, l: '周三' },
  { v: 4, l: '周四' }, { v: 5, l: '周五' }, { v: 6, l: '周六' }, { v: 0, l: '周日' }
]

function toggleWeekday(v: number) {
  if (cronWeekdays.value.includes(v)) {
    if (cronWeekdays.value.length > 1) cronWeekdays.value = cronWeekdays.value.filter(x => x !== v)
  } else {
    cronWeekdays.value = [...cronWeekdays.value, v].sort((a, b) => a - b)
  }
  applyVisualCron()
}

function applyVisualCron() {
  const m = Math.max(0, Math.min(59, Number(cronMinute.value) || 0))
  const h = Math.max(0, Math.min(23, Number(cronHour.value) || 0))
  if (cronVisualMode.value === 'daily') {
    jobForm.value.cron_expr = `${m} ${h} * * *`
  } else if (cronVisualMode.value === 'weekly') {
    const days = cronWeekdays.value.length ? cronWeekdays.value : [1]
    jobForm.value.cron_expr = `${m} ${h} * * ${days.join(',')}`
  } else {
    const iv = Math.max(1, Math.min(24, Number(cronIntervalHours.value) || 4))
    jobForm.value.cron_expr = `${m} */${iv} * * *`
  }
}

const nextFiveRuns = computed(() => {
  const expr = String(jobForm.value.cron_expr || '').trim()
  const parts = expr.split(/\s+/)
  if (parts.length !== 5) return []
  const [mStr, hStr, , , wdStr] = parts
  const matchField = (val: number, spec: string) => {
    if (spec === '*') return true
    if (spec.startsWith('*/')) { const step = parseInt(spec.slice(2), 10); return step > 0 && val % step === 0 }
    return spec.split(',').some(tok => {
      if (tok.includes('-')) { const [a, b] = tok.split('-').map(Number); return val >= a && val <= b }
      return Number(tok) === val
    })
  }
  const pad = (n: number) => String(n).padStart(2, '0')
  const wdNames = ['日', '一', '二', '三', '四', '五', '六']
  const out: string[] = []
  const cur = new Date(Date.now() + 60000)
  cur.setSeconds(0, 0)
  let guard = 0
  while (out.length < 5 && guard < 30000) {
    guard++
    if (matchField(cur.getMinutes(), mStr) && matchField(cur.getHours(), hStr) && matchField(cur.getDay(), wdStr)) {
      out.push(`${cur.getFullYear()}-${pad(cur.getMonth() + 1)}-${pad(cur.getDate())} ${pad(cur.getHours())}:${pad(cur.getMinutes())} (周${wdNames[cur.getDay()]})`)
    }
    cur.setTime(cur.getTime() + 60000)
  }
  return out
})

// 脚本执行器
const scriptTitle = ref('手动脚本')
const scriptContent = ref('echo "hello from KunAIFlow scheduler"\ndate\nuname -a')
const runScriptLoading = ref(false)
const selectedRun = ref<any>(null)
watch(runs, () => { if (selectedRun.value) selectedRun.value = runs.value.find((r: any) => r.id === selectedRun.value.id) || selectedRun.value })
const runTypeFilter = ref<string | null>(localStorage.getItem('kf_sched_type') || null)
const runStatusFilter = ref<string | null>(localStorage.getItem('kf_sched_status') || null)
watch([runTypeFilter, runStatusFilter], () => { localStorage.setItem('kf_sched_type', runTypeFilter.value || ''); localStorage.setItem('kf_sched_status', runStatusFilter.value || '') })
const filteredRuns = computed(() => runs.value.filter(r => (!runTypeFilter.value || r.job_type === runTypeFilter.value) && (!runStatusFilter.value || r.status === runStatusFilter.value)))
const showRunLog = ref(false)

// 外部脚本 Token 与脚本生成
const tokenName = ref('Jenkins / Crontab 触发')
const createdToken = ref('')
const scriptPipeId = ref<string | null>(null)
const scriptBranch = ref('main')

const statusMap: Record<string, { label: string; type: 'success' | 'error' | 'info' | 'primary' | 'warning' }> = {
  queued: { label: '排队中', type: 'info' }, running: { label: '运行中', type: 'primary' },
  succeeded: { label: '成功', type: 'success' }, failed: { label: '失败', type: 'error' },
  canceled: { label: '已取消', type: 'warning' }, triggered: { label: '已下发', type: 'info' }
}

const CRON_HUMAN: Record<string, string> = {
  '*/1 * * * *': '每分钟', '*/5 * * * *': '每 5 分钟', '*/10 * * * *': '每 10 分钟',
  '*/30 * * * *': '每 30 分钟', '0 * * * *': '每小时整点', '0 2 * * *': '每天 02:00',
  '0 9 * * 1-5': '工作日 09:00', '0 0 * * *': '每天 00:00'
}
function cronHuman(expr: string) {
  if (CRON_HUMAN[expr]) return CRON_HUMAN[expr]
  const m = /^\*\/(\d+) \* \* \* \*$/.exec(expr)
  if (m) return `每 ${m[1]} 分钟`
  return ''
}
const activeJobsCount = computed(() => jobs.value.filter(j => j.enabled).length)
const runningRunsCount = computed(() => runs.value.filter(r => r.status === 'running' || r.status === 'queued').length)

const jobCols = [
  { title: '任务名', key: 'name' },
  { title: '类型', key: 'job_type', width: 120 },
  { title: '目标内容', key: 'targetText', width: 280 },
  { title: 'Cron 表达式', key: 'cron_expr', width: 150 },
  { title: '未来执行时间（本地）', key: 'upcomingText', width: 240 },
  { title: '启用', key: 'enabled', width: 80 },
  { title: '操作', key: 'op', width: 210 }
]
const runCols = [
  { title: '开始时间', key: 'started_at', width: 180 },
  { title: '任务', key: 'job_name' },
  { title: '类型', key: 'job_type', width: 90 },
  { title: '触发方式', key: 'trigger_by', width: 190 },
  { title: '状态', key: 'status', width: 90 },
  { title: '操作', key: 'op', width: 170 }
]
const tokenCols = [
  { title: '名称', key: 'name' }, { title: '令牌指纹', key: 'hint', width: 200 },
  { title: '创建时间', key: 'created_at', width: 200 }, { title: '操作', key: 'op', width: 90 }
]

let timer: number | undefined
async function loadAll() {
  try {
    const [j, r, p, t] = await Promise.all([
      api.get('/scheduler/jobs'), api.get('/scheduler/runs'), api.get('/pipelines'), api.get('/trigger-tokens')
    ])
    jobs.value = j; runs.value = r; pipelines.value = p; tokens.value = t
    if (!scriptPipeId.value && p[0]) scriptPipeId.value = p[0].id
  } catch (e) { message.error(errMsg(e)) }
}
onMounted(() => { loadAll(); timer = window.setInterval(loadAll, 5000) })
onUnmounted(() => { if (timer) clearInterval(timer) })

function openNewJob() {
  editJobId.value = null
  jobForm.value = { name: '', job_type: 'pipeline', pipeline_id: pipelines.value[0]?.id || null, branch: 'main', script: 'echo "定时脚本任务"\ndate', paramsText: 'APP_VERSION=cron-1', cron_expr: '*/5 * * * *', enabled: true }
  showJob.value = true
}
function openEditJob(j: any) {
  editJobId.value = j.id
  const pt = Object.entries(j.params || {}).map(([k, v]) => `${k}=${v}`).join('\n')
  jobForm.value = { name: j.name, job_type: j.job_type, pipeline_id: j.pipeline_id, branch: j.branch || 'main', script: j.script, paramsText: pt, cron_expr: j.cron_expr, enabled: j.enabled }
  showJob.value = true
}
async function saveJob() {
  try {
    const params: Record<string, string> = {}
    for (const line of jobForm.value.paramsText.split('\n')) {
      const i = line.indexOf('=')
      if (i > 0) params[line.slice(0, i).trim()] = line.slice(i + 1).trim()
    }
    const payload = {
      name: jobForm.value.name, job_type: jobForm.value.job_type, pipeline_id: jobForm.value.pipeline_id,
      branch: jobForm.value.branch, script: jobForm.value.script, params, cron_expr: jobForm.value.cron_expr, enabled: jobForm.value.enabled
    }
    if (editJobId.value) await api.put(`/scheduler/jobs/${editJobId.value}`, payload)
    else await api.post('/scheduler/jobs', payload)
    showJob.value = false
    message.success('定时任务已保存')
    loadAll()
  } catch (e) { message.error(errMsg(e)) }
}
async function toggleJob(j: any, enabled: boolean) {
  try {
    await api.put(`/scheduler/jobs/${j.id}`, { name: j.name, job_type: j.job_type, pipeline_id: j.pipeline_id, branch: j.branch, script: j.script, params: j.params, cron_expr: j.cron_expr, enabled })
    j.enabled = enabled
  } catch (e) { message.error(errMsg(e)); loadAll() }
}
async function runJobNow(j: any) {
  try {
    const r = await api.post(`/scheduler/jobs/${j.id}/run`)
    message.success(`任务已立即执行（ref=${String(r.ref_id).slice(0, 8)}）`)
    loadAll()
  } catch (e) { message.error(errMsg(e)) }
}
async function delJob(j: any) {
  if (!await confirmDialog(dialog, { title: '删除定时任务', content: `确认删除「${j.name}」？`, positiveText: '删除', negativeText: '取消' })) return
  try {
    await api.del(`/scheduler/jobs/${j.id}`)
    loadAll()
  } catch (e) { message.error(errMsg(e)) }
}

async function runScript() {
  runScriptLoading.value = true
  try {
    const r = await api.post('/scheduler/script-runs', { name: scriptTitle.value, command: scriptContent.value })
    message.success('脚本已下发执行，可在下方查看运行结果')
    await loadAll()
    selectedRun.value = runs.value.find(x => x.id === r.run_id) || null
    showRunLog.value = true
  } catch (e) { message.error(errMsg(e)) } finally { runScriptLoading.value = false }
}

async function makeToken() {
  if (!tokenName.value.trim()) return message.warning('请填写令牌用途名称')
  try {
    const r = await api.post('/trigger-tokens', { name: tokenName.value })
    createdToken.value = r.token
    message.success('令牌已生成，请立即复制保存（之后不再显示完整值）')
    loadAll()
  } catch (e) { message.error(errMsg(e)) }
}
async function revokeToken(t: any) {
  try { await api.del(`/trigger-tokens/${t.id}`); message.success('令牌已吊销'); loadAll() } catch (e) { message.error(errMsg(e)) }
}

const generatedScript = computed(() => {
  const origin = window.location.origin
  const token = createdToken.value || '<在此填入你的 kftrig_ 令牌>'
  const pid = scriptPipeId.value || '<pipeline_id>'
  return `#!/usr/bin/env bash
# KunAIFlow 外部脚本触发（可放入 crontab 由系统定时调用）
set -euo pipefail
curl -sS -X POST "${origin}/api/pipelines/${pid}/run" \\
  -H "Authorization: Bearer ${token}" \\
  -H "Content-Type: application/json" \\
  -d '{"branch":"${scriptBranch}","params":{"APP_VERSION":"script-$(date +%s)"}}'
echo`
})
const crontabLine = computed(() => `*/10 * * * * /usr/bin/bash /path/to/trigger-flow.sh >> /var/log/kunai-flow-trigger.log 2>&1`)

function copy(txt: string, tip = '已复制到剪贴板') { navigator.clipboard?.writeText(txt); message.success(tip) }
function openRunLog(r: any) { selectedRun.value = r; showRunLog.value = true }
function goBuild(row: any) {
  if (!row?.ref_id) return
  if (row.is_workflow_run) router.push(`/runs/${row.ref_id}`)
  else router.push(`/builds?id=${row.ref_id}`)
}
</script>

<template>
  <div class="kf-page">
    <div class="kf-head">
      <div><h1 class="kf-title">调度中心</h1></div>
      <div class="kf-flex">
        <n-button size="small" @click="router.push('/pipelines')">去工作流配置</n-button>
        <n-button size="small" type="primary" @click="tab = 'jobs'; openNewJob()">新建定时任务</n-button>
      </div>
    </div>

    <div class="kf-kpi-grid">
      <div class="kf-kpi-card">
        <div class="kf-kpi-top">
          <span class="kf-kpi-label">已启用的定时任务</span>
          <span class="kf-kpi-icon"><Clock :size="15" :stroke-width="1.9" /></span>
        </div>
        <div class="kf-kpi-val">{{ activeJobsCount }}</div>
        <div class="kf-kpi-foot">后台调度器每 15 秒巡检触发</div>
      </div>
      <div class="kf-kpi-card">
        <div class="kf-kpi-top">
          <span class="kf-kpi-label">正在执行 / 排队</span>
          <span class="kf-kpi-icon warn"><Play :size="15" :stroke-width="1.9" /></span>
        </div>
        <div class="kf-kpi-val">{{ runningRunsCount }}</div>
        <div class="kf-kpi-foot">全局并发池统一调度（默认 4）</div>
      </div>
      <div class="kf-kpi-card">
        <div class="kf-kpi-top">
          <span class="kf-kpi-label">累计调度记录</span>
          <span class="kf-kpi-icon success"><ListChecks :size="15" :stroke-width="1.9" /></span>
        </div>
        <div class="kf-kpi-val">{{ runs.length }}</div>
        <div class="kf-kpi-foot">脚本任务超时保护 120 秒</div>
      </div>
    </div>

    <n-card size="small">
      <n-tabs v-model:value="tab" type="line" animated>
        <n-tab-pane name="jobs" tab="Cron 定时任务">
          <div class="kf-muted" style="margin-bottom:10px">Cron 支持 5 段（分 时 日 月 周）或 6 段（含秒）；任务可定时触发流水线（带分支与参数），也可直接执行一段 Shell 脚本。</div>
          <n-empty v-if="!jobs.length" description="还没有定时任务" style="padding:20px 0">
            <template #extra><n-button size="small" type="primary" @click="openNewJob">新建定时任务</n-button></template>
          </n-empty>
          <KfTable v-else :columns="jobCols" :data="jobs.map(j => ({
            ...j,
            targetText: j.job_type === 'pipeline' ? `流水线: ${j.pipeline_name || j.pipeline_id} (${j.branch || '默认分支'})` : (j.script || '').slice(0, 80),
            upcomingText: (j.upcoming || []).join('  |  ') || '—'
          }))">
            <template #cell-job_type="{ row }"><n-tag size="small" :bordered="false" :type="row.job_type === 'pipeline' ? 'primary' : 'success'">{{ row.job_type === 'pipeline' ? '流水线' : 'Shell 脚本' }}</n-tag></template>
            <template #cell-cron_expr="{ row }"><code class="kf-mono" style="font-weight:600">{{ row.cron_expr }}</code><div v-if="cronHuman(row.cron_expr)" class="kf-muted" style="font-size:11px">{{ cronHuman(row.cron_expr) }}</div></template>
            <template #cell-enabled="{ row }"><n-switch size="small" :value="row.enabled" @update:value="(v: boolean) => toggleJob(row, v)" /></template>
            <template #cell-op="{ row }">
              <div class="kf-flex" style="gap:4px">
                <n-button size="tiny" type="primary" secondary @click="runJobNow(row)">立即执行</n-button>
                <n-button size="tiny" @click="openEditJob(row)">编辑</n-button>
                <n-button v-if="session.role === 'admin'" size="tiny" text type="error" @click="delJob(row)">删</n-button>
              </div>
            </template>
          </KfTable>
          <n-card v-if="filteredRuns.length" size="small" embedded title="最近调度执行" style="margin-top:14px">
            <KfTable :columns="runCols" :data="filteredRuns.slice(0, 5)">
              <template #cell-started_at="{ row }"><span :title="timeAgo(row.started_at)">{{ toLocal(row.started_at) }}</span></template>
              <template #cell-job_type="{ row }"><n-tag size="tiny" :bordered="false">{{ row.job_type === 'script' ? '脚本' : '流水线' }}</n-tag></template>
              <template #cell-status="{ row }"><n-tag size="tiny" :bordered="false" :type="statusMap[row.status]?.type || 'info'">{{ statusMap[row.status]?.label || row.status }}</n-tag></template>
              <template #cell-op="{ row }">
                <n-button v-if="row.job_type === 'script'" size="tiny" text type="primary" @click="openRunLog(row)">脚本/日志</n-button>
                <n-button v-else size="tiny" text type="primary" @click="goBuild(row)">看构建详情</n-button>
              </template>
            </KfTable>
          </n-card>
        </n-tab-pane>

        <n-tab-pane name="scripts" tab="脚本执行器">
          <n-grid :cols="2" :x-gap="16">
            <n-gi>
              <n-card size="small" embedded title="立即运行一段 Shell 脚本（在本机服务器执行）">
                <div style="margin-bottom:8px"><n-input v-model:value="scriptTitle" size="small" placeholder="脚本名称 / 用途说明" /></div>
                <textarea v-model="scriptContent" class="script-editor" spellcheck="false"></textarea>
                <div class="kf-flex" style="margin-top:10px;justify-content:flex-end">
                  <n-button size="small" type="primary" :loading="runScriptLoading" @click="runScript">立即执行脚本</n-button>
                </div>
              </n-card>
            </n-gi>
            <n-gi>
              <n-card size="small" embedded title="脚本与定时任务运行历史">
                <div class="kf-flex" style="margin-bottom:8px">
                  <n-select v-model:value="runTypeFilter" size="small" clearable placeholder="类型" style="width:110px" :options="[{label:'流水线',value:'pipeline'},{label:'脚本',value:'script'}]" />
                  <n-select v-model:value="runStatusFilter" size="small" clearable placeholder="状态" style="width:110px" :options="[{label:'成功',value:'succeeded'},{label:'失败',value:'failed'},{label:'运行中',value:'running'}]" />
                </div>
                <KfTable :columns="runCols.map(c => ({ ...c, width: ['started_at','job_type'].includes(c.key) ? undefined : c.width }))" :data="filteredRuns.slice(0, 15)">
                  <template #cell-started_at="{ row }"><span :title="timeAgo(row.started_at)">{{ toLocal(row.started_at) }}</span></template>
                  <template #cell-job_type="{ row }"><n-tag size="tiny" :bordered="false">{{ row.job_type === 'script' ? '脚本' : '流水线' }}</n-tag></template>
                  <template #cell-status="{ row }"><n-tag size="tiny" :bordered="false" :type="statusMap[row.status]?.type || 'info'">{{ statusMap[row.status]?.label || row.status }}</n-tag></template>
                  <template #cell-op="{ row }">
                    <n-button v-if="row.job_type === 'script'" size="tiny" text type="primary" @click="openRunLog(row)">脚本/日志</n-button>
                    <n-button v-else size="tiny" text type="primary" @click="goBuild(row)">看构建详情</n-button>
                  </template>
                </KfTable>
              </n-card>
            </n-gi>
          </n-grid>
        </n-tab-pane>

        <n-tab-pane name="runs" tab="全部调度运行记录">
          <div class="kf-flex" style="margin-bottom:10px">
            <n-select v-model:value="runTypeFilter" size="small" clearable placeholder="全部类型" style="width:130px" :options="[{label:'流水线',value:'pipeline'},{label:'脚本',value:'script'}]" />
            <n-select v-model:value="runStatusFilter" size="small" clearable placeholder="全部状态" style="width:130px" :options="[{label:'成功',value:'succeeded'},{label:'失败',value:'failed'},{label:'运行中',value:'running'}]" />
          </div>
          <KfTable :columns="runCols" :data="filteredRuns">
            <template #cell-started_at="{ row }"><span :title="timeAgo(row.started_at)">{{ toLocal(row.started_at) }}</span></template>
            <template #cell-job_type="{ row }"><n-tag size="tiny" :bordered="false">{{ row.job_type === 'script' ? '脚本' : '流水线' }}</n-tag></template>
            <template #cell-status="{ row }"><n-tag size="tiny" :bordered="false" :type="statusMap[row.status]?.type || 'info'">{{ statusMap[row.status]?.label || row.status }}</n-tag></template>
            <template #cell-op="{ row }">
              <n-button v-if="row.job_type === 'script'" size="tiny" text type="primary" @click="openRunLog(row)">查看日志</n-button>
              <n-button v-else size="tiny" text type="primary" @click="goBuild(row)">打开构建</n-button>
            </template>
          </KfTable>
        </n-tab-pane>

        <n-tab-pane name="tokens" tab="外部脚本触发（crontab / Shell）">
          <n-alert type="success" :bordered="false" style="margin-bottom:14px"
            title="用于外部服务器、Jenkins、Shell 脚本或 Linux crontab 主动调用 KunAIFlow 触发打包。触发令牌使用 SHA-256 哈希存储，权限严格限制为：触发构建、取消、重跑、查询构建与跑测试，无法修改项目/凭据/成员。" />

          <n-grid :cols="2" :x-gap="16">
            <n-gi>
              <n-card size="small" embedded title="1. 管理触发令牌">
                <div class="kf-flex" style="margin-bottom:12px">
                  <n-input v-model:value="tokenName" size="small" placeholder="令牌用途说明" style="flex:1" />
                  <n-button size="small" type="primary" @click="makeToken">生成新令牌</n-button>
                </div>
                <div v-if="createdToken" class="kf-muted" style="margin-bottom:10px;color:var(--kf-success-ink)">本次生成的明文令牌（只显示这一次）：</div>
                <pre v-if="createdToken" class="kf-log" style="margin-bottom:10px;user-select:all">{{ createdToken }}</pre>
                <KfTable :columns="tokenCols" :data="tokens">
                  <template #cell-created_at="{ row }">{{ toLocal(row.created_at) }}</template>
                  <template #cell-op="{ row }"><n-button size="tiny" text type="error" @click="revokeToken(row)">吊销</n-button></template>
                </KfTable>
              </n-card>
            </n-gi>
            <n-gi>
              <n-card size="small" embedded title="2. 生成可执行的触发脚本（Bash / Crontab）">
                <div class="kf-flex" style="margin-bottom:10px">
                  <n-select v-model:value="scriptPipeId" size="small" :options="pipelines.map(p => ({ label: p.name, value: p.id }))" placeholder="选择流水线" style="flex:2" />
                  <n-input v-model:value="scriptBranch" size="small" placeholder="分支 main" style="width:100px" />
                </div>
                <pre class="kf-log" style="margin-bottom:8px">{{ generatedScript }}</pre>
                <div class="kf-muted" style="margin-bottom:4px">对应 crontab 写法示例：</div>
                <code class="kf-mono kf-muted" style="display:block;margin-bottom:8px">{{ crontabLine }}</code>
                <n-button size="small" type="primary" @click="copy(generatedScript, '触发脚本已复制')">复制触发脚本</n-button>
              </n-card>
            </n-gi>
          </n-grid>
        </n-tab-pane>
      </n-tabs>
    </n-card>

    <!-- 新建/编辑定时任务弹窗 -->
    <n-modal v-model:show="showJob" style="width:600px">
      <n-card :title="editJobId ? '编辑定时任务' : '新建定时任务'" :bordered="false" size="small">
        <n-form label-width="100" size="small">
          <n-form-item label="任务名称"><n-input v-model:value="jobForm.name" placeholder="如：每天凌晨打包主分支" /></n-form-item>
          <n-form-item label="任务类型">
            <n-radio-group v-model:value="jobForm.job_type">
              <n-radio value="pipeline">定时触发流水线</n-radio><n-radio value="script">定时执行 Shell 脚本</n-radio>
            </n-radio-group>
          </n-form-item>
          <n-form-item label="Cron 表达式">
            <div style="width:100%">
              <n-input v-model:value="jobForm.cron_expr" class="kf-mono" placeholder="*/5 * * * *" />
              <div class="kf-flex" style="margin-top:6px">
                <n-button v-for="p in cronPresets" :key="p.value" size="tiny" :type="jobForm.cron_expr === p.value ? 'primary' : 'default'" secondary @click="jobForm.cron_expr = p.value">{{ p.label }}</n-button>
              </div>
              <div class="cron-builder">
                <div class="kf-flex" style="justify-content:space-between;margin-bottom:8px">
                  <span style="font-size:11px;font-weight:600">可视化生成器</span>
                  <n-button-group size="tiny">
                    <n-button :type="cronVisualMode === 'daily' ? 'primary' : 'default'" @click="cronVisualMode = 'daily'; applyVisualCron()">按天</n-button>
                    <n-button :type="cronVisualMode === 'weekly' ? 'primary' : 'default'" @click="cronVisualMode = 'weekly'; applyVisualCron()">按周</n-button>
                    <n-button :type="cronVisualMode === 'interval' ? 'primary' : 'default'" @click="cronVisualMode = 'interval'; applyVisualCron()">按间隔</n-button>
                  </n-button-group>
                </div>
                <div v-if="cronVisualMode === 'weekly'" class="kf-flex" style="margin-bottom:8px;gap:4px">
                  <n-button v-for="w in weekdayOpts" :key="w.v" size="tiny" :type="cronWeekdays.includes(w.v) ? 'primary' : 'default'" secondary @click="toggleWeekday(w.v)">{{ w.l }}</n-button>
                </div>
                <div class="kf-flex" style="gap:8px;margin-bottom:8px">
                  <template v-if="cronVisualMode === 'interval'">
                    <span class="kf-muted">每隔</span>
                    <n-input-number v-model:value="cronIntervalHours" :min="1" :max="24" size="tiny" style="width:86px" @update:value="applyVisualCron" />
                    <span class="kf-muted">小时，第</span>
                  </template>
                  <template v-else>
                    <span class="kf-muted">时间</span>
                    <n-input-number v-model:value="cronHour" :min="0" :max="23" size="tiny" style="width:86px" @update:value="applyVisualCron" />
                    <span class="kf-muted">时</span>
                  </template>
                  <n-input-number v-model:value="cronMinute" :min="0" :max="59" size="tiny" style="width:86px" @update:value="applyVisualCron" />
                  <span class="kf-muted">分</span>
                </div>
                <div v-if="nextFiveRuns.length" class="cron-preview">
                  <div class="kf-muted" style="font-size:11px;margin-bottom:4px">未来 5 次触发时间预览：</div>
                  <div class="cron-preview-list">
                    <span v-for="(t, idx) in nextFiveRuns" :key="idx" class="kf-mono cron-chip">{{ idx + 1 }}. {{ t }}</span>
                  </div>
                </div>
              </div>
            </div>
          </n-form-item>

          <template v-if="jobForm.job_type === 'pipeline'">
            <n-form-item label="目标流水线">
              <n-select v-model:value="jobForm.pipeline_id" :options="pipelines.map(p => ({ label: `${p.project_name} · ${p.name}`, value: p.id }))" />
            </n-form-item>
            <n-form-item label="构建分支"><n-input v-model:value="jobForm.branch" placeholder="main（留空用项目默认分支）" /></n-form-item>
            <n-form-item label="构建参数"><n-input v-model:value="jobForm.paramsText" type="textarea" placeholder="每行 KEY=VALUE" :rows="2" /></n-form-item>
          </template>
          <n-form-item v-else label="Shell 脚本"><n-input v-model:value="jobForm.script" type="textarea" :rows="5" class="kf-mono" placeholder="echo hello" /></n-form-item>
          <n-form-item label="启用状态"><n-switch v-model:value="jobForm.enabled" size="small" /></n-form-item>
        </n-form>
        <template #footer><div class="kf-flex" style="justify-content:flex-end">
          <n-button size="small" @click="showJob = false">取消</n-button><n-button size="small" type="primary" @click="saveJob">保存任务</n-button>
        </div></template>
      </n-card>
    </n-modal>

    <!-- 日志弹窗 -->
    <n-modal v-model:show="showRunLog" style="width:760px">
      <n-card :title="`执行详情 · ${selectedRun?.job_name || ''}`" :bordered="false" size="small">
        <template v-if="selectedRun">
          <div class="kf-flex" style="margin-bottom:10px">
            <n-tag size="small" :bordered="false" :type="statusMap[selectedRun.status]?.type || 'info'">{{ selectedRun.status }}</n-tag>
            <span class="kf-muted">{{ toLocal(selectedRun.started_at) }}</span>
            <n-button size="tiny" @click="loadAll">刷新状态</n-button>
          </div>
          <div class="kf-muted">执行的脚本：</div>
          <pre class="kf-log" style="max-height:140px;margin:6px 0 12px">{{ selectedRun.command }}</pre>
          <div class="kf-muted">运行输出：</div>
          <pre class="kf-log" style="max-height:300px;margin-top:6px">{{ selectedRun.log || '（执行中或暂无输出，5 秒自动刷新列表）' }}</pre>
        </template>
      </n-card>
    </n-modal>
  </div>
</template>

<style scoped>
.script-editor { width: 100%; height: 260px; background: #0f172a; color: #e2e8f0; border-radius: 8px; border: 1px solid #1e293b; padding: 12px; font-family: 'JetBrains Mono', Menlo, monospace; font-size: 12.5px; line-height: 1.6; resize: vertical; box-sizing: border-box; outline: none; }
.script-editor:focus { border-color: #3b82f6; }
.cron-builder { margin-top: 8px; padding: 10px 12px; border-radius: 8px; border: 1px solid var(--kf-border); background: var(--kf-surface-soft); }
.cron-preview { padding-top: 6px; border-top: 1px dashed var(--kf-border); }
.cron-preview-list { display: flex; flex-wrap: wrap; gap: 6px; }
.cron-chip { font-size: 11px; padding: 2px 6px; border-radius: 5px; background: var(--kf-surface); border: 1px solid var(--kf-border); }
</style>
