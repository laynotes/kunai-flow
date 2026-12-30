<script setup lang="ts">
import { computed, onMounted, onUnmounted, ref } from 'vue'
import { useRouter } from 'vue-router'
import { useDialog, useMessage } from 'naive-ui'
import KfTable from '@/components/common/KfTable.vue'
import { api, errMsg } from '@/api'
import { confirmDialog } from '@/confirm'
import { session } from '@/store'
import { toLocal } from '@/time'

const router = useRouter()
const message = useMessage()
const dialog = useDialog()
const activeTab = ref<'probes' | 'agents'>('probes')

const monitors = ref<any[]>([])
const agents = ref<any[]>([])
const envs = ref<any[]>([])
const loading = ref(false)
const checkingId = ref<string | null>(null)
let timer: number | undefined

// Create / Edit modal
const showModal = ref(false)
const editId = ref<string | null>(null)
const saving = ref(false)
const pickedEnvId = ref<string | null>(null)
const form = ref({
  name: '',
  kind: 'http',
  target: '',
  method: 'GET',
  expected_status: 200 as number | null,
  expected_contains: '',
  interval_secs: 60 as number | null,
  timeout_secs: 10 as number | null,
  fail_threshold: 2 as number | null,
  enabled: true,
  project_id: '',
  environment_id: '',
})

// History Drawer
const showHistory = ref(false)
const historyLoading = ref(false)
const historyData = ref<any>(null)

async function loadAll() {
  loading.value = true
  try {
    const [m, a, e] = await Promise.all([
      api.get('/monitors').catch(() => []),
      api.get('/agents').catch(() => []),
      api.get('/environments').catch(() => []),
    ])
    monitors.value = Array.isArray(m) ? m : []
    agents.value = Array.isArray(a) ? a : []
    envs.value = Array.isArray(e) ? e : []
  } finally {
    loading.value = false
  }
}

onMounted(() => {
  loadAll()
  timer = window.setInterval(loadAll, 15000)
})
onUnmounted(() => {
  if (timer) clearInterval(timer)
})

// Probe KPIs
const probeKpis = computed(() => {
  const list = monitors.value
  const total = list.length
  const up = list.filter(m => m.status === 'up').length
  const down = list.filter(m => m.status === 'down' || m.status === 'degraded').length
  const withUptime = list.filter(m => m.uptime_24h !== null && m.uptime_24h !== undefined)
  const avgUptime = withUptime.length
    ? (withUptime.reduce((s, m) => s + Number(m.uptime_24h || 0), 0) / withUptime.length).toFixed(2)
    : '—'
  const checked = list.filter(m => m.last_checked_at)
  const avgLatency = checked.length
    ? Math.round(checked.reduce((s, m) => s + Number(m.last_latency_ms || 0), 0) / checked.length)
    : null
  return { total, up, down, avgUptime, avgLatency }
})

// Agent KPIs
const agentKpis = computed(() => {
  const list = agents.value
  const total = list.length
  const online = list.filter(a => a.online).length
  const withMetrics = list.filter(a => a.online && a.metrics && a.metrics.mem_total_bytes > 0)
  const avgCpu = withMetrics.length
    ? (withMetrics.reduce((s, a) => s + Number(a.metrics.cpu_percent || 0), 0) / withMetrics.length).toFixed(1)
    : '—'
  const avgMem = withMetrics.length
    ? (withMetrics.reduce((s, a) => s + pct(a.metrics.mem_used_bytes, a.metrics.mem_total_bytes), 0) / withMetrics.length).toFixed(1)
    : '—'
  return { total, online, avgCpu, avgMem }
})

const envFillOptions = computed(() =>
  envs.value
    .filter(e => e.config?.base_url)
    .map(e => ({
      label: `${e.project_name || '项目'} · ${e.name} (${e.config.base_url})`,
      value: e.id,
    }))
)

function onPickEnv(id: string | null) {
  pickedEnvId.value = id
  if (!id) return
  const e = envs.value.find(x => x.id === id)
  if (!e) return
  form.value.name = `${e.project_name || '服务'} · ${e.name}`
  form.value.kind = 'http'
  form.value.target = e.config?.base_url || ''
  form.value.project_id = e.project_id || ''
  form.value.environment_id = e.id
}

function openCreate() {
  editId.value = null
  pickedEnvId.value = null
  form.value = {
    name: '',
    kind: 'http',
    target: '',
    method: 'GET',
    expected_status: 200,
    expected_contains: '',
    interval_secs: 60,
    timeout_secs: 10,
    fail_threshold: 2,
    enabled: true,
    project_id: '',
    environment_id: '',
  }
  showModal.value = true
}

function openEdit(m: any) {
  editId.value = m.id
  pickedEnvId.value = m.environment_id || null
  form.value = {
    name: m.name,
    kind: m.kind || 'http',
    target: m.target || '',
    method: m.method || 'GET',
    expected_status: m.expected_status ?? 200,
    expected_contains: m.expected_contains || '',
    interval_secs: m.interval_secs ?? 60,
    timeout_secs: m.timeout_secs ?? 10,
    fail_threshold: m.fail_threshold ?? 2,
    enabled: !!m.enabled,
    project_id: m.project_id || '',
    environment_id: m.environment_id || '',
  }
  showModal.value = true
}

async function saveMonitor() {
  if (!form.value.name.trim() || !form.value.target.trim()) {
    return message.warning('请填写监控名称和探测目标')
  }
  saving.value = true
  try {
    const body = {
      name: form.value.name.trim(),
      kind: form.value.kind,
      target: form.value.target.trim(),
      method: form.value.method,
      expected_status: form.value.kind === 'http' ? (form.value.expected_status ?? 200) : 0,
      expected_contains: form.value.kind === 'http' ? form.value.expected_contains.trim() : '',
      interval_secs: form.value.interval_secs ?? 60,
      timeout_secs: form.value.timeout_secs ?? 10,
      fail_threshold: form.value.fail_threshold ?? 2,
      enabled: form.value.enabled,
      project_id: form.value.project_id,
      environment_id: form.value.environment_id,
    }
    if (editId.value) {
      await api.put(`/monitors/${editId.value}`, body)
      message.success('监控项已更新')
    } else {
      await api.post('/monitors', body)
      message.success('监控项已创建')
    }
    showModal.value = false
    loadAll()
  } catch (e) {
    message.error(errMsg(e))
  } finally {
    saving.value = false
  }
}

async function toggleMonitor(m: any, enabled: boolean) {
  try {
    await api.put(`/monitors/${m.id}`, { ...m, enabled })
    m.enabled = enabled
  } catch (e) {
    message.error(errMsg(e))
  }
}

async function checkNow(m: any) {
  checkingId.value = m.id
  try {
    const res = await api.post(`/monitors/${m.id}/check`, {})
    if (res.ok) {
      message.success(`「${m.name}」拨测正常 · ${res.latency_ms} ms`)
    } else {
      message.warning(`「${m.name}」拨测异常：${res.error || '未知错误'}`)
    }
    loadAll()
    if (showHistory.value && historyData.value?.monitor?.id === m.id) {
      openHistory(m)
    }
  } catch (e) {
    message.error(errMsg(e))
  } finally {
    checkingId.value = null
  }
}

async function delMonitor(m: any) {
  if (!await confirmDialog(dialog, {
    title: '删除监控项',
    content: `确认删除监控「${m.name}」及其历史拨测记录？`,
    positiveText: '确认删除',
    negativeText: '取消',
  })) return
  try {
    await api.del(`/monitors/${m.id}`)
    message.success('已删除')
    loadAll()
  } catch (e) {
    message.error(errMsg(e))
  }
}

async function openHistory(m: any) {
  showHistory.value = true
  historyLoading.value = true
  try {
    historyData.value = await api.get(`/monitors/${m.id}/history`, { limit: '60' })
  } catch (e) {
    message.error(errMsg(e))
  } finally {
    historyLoading.value = false
  }
}

const monitorCols = [
  { title: '监控项', key: 'name' },
  { title: '协议', key: 'kind', width: 68 },
  { title: '探测目标', key: 'target', width: 220 },
  { title: '状态', key: 'status', width: 78 },
  { title: '近期拨测', key: 'spark', width: 108 },
  { title: '24h SLA', key: 'uptime', width: 82 },
  { title: '耗时', key: 'latency', width: 72 },
  { title: '启用', key: 'enabled', width: 64 },
  { title: '操作', key: 'op', width: 205 },
]

const statusMeta: Record<string, { label: string; dot: string; type: 'success' | 'warning' | 'error' | 'default' }> = {
  up: { label: '正常', dot: 'succeeded', type: 'success' },
  degraded: { label: '抖动', dot: 'waiting_approval', type: 'warning' },
  down: { label: '异常', dot: 'failed', type: 'error' },
  unknown: { label: '待探测', dot: 'idle', type: 'default' },
}

const historyMaxLatency = computed(() => {
  const list = historyData.value?.checks || []
  return Math.max(20, ...list.map((c: any) => Number(c.latency_ms || 0)))
})

const historySeries = computed(() => [...(historyData.value?.checks || [])].reverse())

function pct(used: number, total: number): number {
  if (!total || total <= 0) return 0
  return Math.min(100, Math.max(0, Number(((used / total) * 100).toFixed(1))))
}
function barColor(p: number): string {
  if (p >= 85) return 'var(--kf-danger-ink)'
  if (p >= 65) return 'var(--kf-warn-ink)'
  return 'var(--kf-success-ink)'
}
function fmtBytes(b: number): string {
  if (!b || b <= 0) return '0 B'
  const units = ['B', 'KB', 'MB', 'GB', 'TB']
  let v = b
  let i = 0
  while (v >= 1024 && i < units.length - 1) { v /= 1024; i++ }
  return `${v.toFixed(v >= 100 || i === 0 ? 0 : 1)} ${units[i]}`
}
function fmtUptime(secs: number): string {
  if (!secs || secs <= 0) return '—'
  const d = Math.floor(secs / 86400)
  const h = Math.floor((secs % 86400) / 3600)
  const m = Math.floor((secs % 3600) / 60)
  if (d > 0) return `${d}天 ${h}小时`
  if (h > 0) return `${h}小时 ${m}分`
  return `${m}分`
}
function sparkHeight(recent: any[], ms: number): string {
  const max = Math.max(20, ...recent.map(x => Number(x.latency_ms || 0)))
  return `${Math.max(20, Math.round((Number(ms || 0) / max) * 100))}%`
}
</script>

<template>
  <div class="kf-page">
    <div class="kf-head">
      <div>
        <h1 class="kf-title">持续监控</h1>
      </div>
      <div class="kf-flex" style="gap:8px">
        <n-button size="small" :loading="loading" @click="loadAll">刷新</n-button>
        <n-button v-if="activeTab === 'probes'" size="small" type="primary" @click="openCreate">+ 新建拨测监控</n-button>
        <n-button v-else size="small" @click="router.push('/servers')">前往探针管理</n-button>
      </div>
    </div>

    <n-tabs v-model:value="activeTab" type="line" style="margin-bottom:14px">
      <n-tab name="probes">服务拨测（HTTP / TCP）</n-tab>
      <n-tab name="agents">
        探针主机指标（kunai-agent）
        <n-tag v-if="agentKpis.online" size="tiny" :bordered="false" type="success" style="margin-left:6px">
          {{ agentKpis.online }} 在线
        </n-tag>
      </n-tab>
    </n-tabs>

    <!-- Tab 1: 服务拨测 -->
    <template v-if="activeTab === 'probes'">
      <div class="mon-kpis">
        <div class="mon-kpi">
          <div class="mon-kpi-label">监控目标</div>
          <div class="mon-kpi-val kf-num">{{ probeKpis.total }}</div>
        </div>
        <div class="mon-kpi">
          <div class="mon-kpi-label">正常 / 异常</div>
          <div class="mon-kpi-val kf-num">
            <span style="color:var(--kf-success-ink)">{{ probeKpis.up }}</span>
            <span class="kf-muted" style="font-size:16px;margin:0 4px">/</span>
            <span :style="{ color: probeKpis.down ? 'var(--kf-danger-ink)' : 'var(--kf-muted)' }">{{ probeKpis.down }}</span>
          </div>
        </div>
        <div class="mon-kpi">
          <div class="mon-kpi-label">24h 平均可用率</div>
          <div class="mon-kpi-val kf-num">{{ probeKpis.avgUptime === '—' ? '—' : `${probeKpis.avgUptime}%` }}</div>
        </div>
        <div class="mon-kpi">
          <div class="mon-kpi-label">平均响应耗时</div>
          <div class="mon-kpi-val kf-num">{{ probeKpis.avgLatency !== null ? `${probeKpis.avgLatency} ms` : '—' }}</div>
        </div>
      </div>

      <n-card size="small">
        <KfTable :columns="monitorCols" :data="monitors" empty="暂无拨测监控项，点击右上角「+ 新建拨测监控」开始持续探测服务健康度">
          <template #cell-name="{ row }">
            <div style="font-weight:600">{{ row.name }}</div>
            <div v-if="row.project_name || row.env_name" class="kf-muted" style="font-size:11.5px">
              {{ row.project_name || '' }}<span v-if="row.project_name && row.env_name"> · </span>{{ row.env_name || '' }}
            </div>
          </template>
          <template #cell-kind="{ row }">
            <n-tag size="tiny" :bordered="false" :type="row.kind === 'tcp' ? 'warning' : 'info'">
              {{ String(row.kind || 'http').toUpperCase() }}
            </n-tag>
          </template>
          <template #cell-target="{ row }">
            <div class="kf-mono" style="overflow:hidden;text-overflow:ellipsis;white-space:nowrap;font-size:12px" :title="row.target">
              {{ row.target }}
            </div>
            <div class="kf-muted" style="font-size:11px">每 {{ row.interval_secs }}s · 阈值 {{ row.fail_threshold }} 次</div>
          </template>
          <template #cell-status="{ row }">
            <span class="mon-status" :title="row.last_error || ''">
              <i class="kf-status-dot" :class="statusMeta[row.status]?.dot || 'idle'" />
              <span>{{ statusMeta[row.status]?.label || row.status }}</span>
            </span>
          </template>
          <template #cell-spark="{ row }">
            <div v-if="row.recent?.length" class="spark-bars" title="最近最多 20 次拨测耗时与状态">
              <span
                v-for="(pt, idx) in row.recent"
                :key="idx"
                class="spark-bar"
                :class="pt.ok ? 'ok' : 'err'"
                :style="{ height: sparkHeight(row.recent, pt.latency_ms) }"
                :title="`${toLocal(pt.checked_at)} · ${pt.ok ? '正常' : '失败'} · ${pt.latency_ms}ms`"
              />
            </div>
            <span v-else class="kf-muted">—</span>
          </template>
          <template #cell-uptime="{ row }">
            <span class="kf-num" :style="{ color: row.uptime_24h === null ? undefined : Number(row.uptime_24h) >= 99 ? 'var(--kf-success-ink)' : Number(row.uptime_24h) >= 95 ? 'var(--kf-warn-ink)' : 'var(--kf-danger-ink)' }">
              {{ row.uptime_24h !== null && row.uptime_24h !== undefined ? `${row.uptime_24h}%` : '—' }}
            </span>
          </template>
          <template #cell-latency="{ row }">
            <span class="kf-num">{{ row.last_checked_at ? `${row.last_latency_ms} ms` : '—' }}</span>
          </template>
          <template #cell-enabled="{ row }">
            <n-switch size="small" :value="row.enabled" @update:value="(v: boolean) => toggleMonitor(row, v)" />
          </template>
          <template #cell-op="{ row }">
            <div class="kf-flex" style="gap:8px;white-space:nowrap">
              <n-button size="tiny" text type="primary" :loading="checkingId === row.id" @click="checkNow(row)">拨测</n-button>
              <n-button size="tiny" text @click="openHistory(row)">历史</n-button>
              <n-button size="tiny" text @click="openEdit(row)">编辑</n-button>
              <n-button v-if="session.role === 'admin'" size="tiny" text type="error" @click="delMonitor(row)">删除</n-button>
            </div>
          </template>
        </KfTable>
        <div class="kf-muted" style="margin-top:10px;font-size:12px">
          状态跃迁触发告警：连续失败达到阈值发送 <code>monitor.down</code>，恢复正常发送 <code>monitor.recovered</code>（飞书 / 钉钉 / 企业微信 / 邮件 / Webhook 通用）。
        </div>
      </n-card>
    </template>

    <!-- Tab 2: 探针主机指标 -->
    <template v-else>
      <div class="mon-kpis">
        <div class="mon-kpi">
          <div class="mon-kpi-label">探针节点总数</div>
          <div class="mon-kpi-val kf-num">{{ agentKpis.total }}</div>
        </div>
        <div class="mon-kpi">
          <div class="mon-kpi-label">在线节点</div>
          <div class="mon-kpi-val kf-num" style="color:var(--kf-success-ink)">{{ agentKpis.online }}</div>
        </div>
        <div class="mon-kpi">
          <div class="mon-kpi-label">在线平均 CPU</div>
          <div class="mon-kpi-val kf-num">{{ agentKpis.avgCpu === '—' ? '—' : `${agentKpis.avgCpu}%` }}</div>
        </div>
        <div class="mon-kpi">
          <div class="mon-kpi-label">在线平均内存</div>
          <div class="mon-kpi-val kf-num">{{ agentKpis.avgMem === '—' ? '—' : `${agentKpis.avgMem}%` }}</div>
        </div>
      </div>

      <div v-if="agents.length" class="agent-grid">
        <div v-for="a in agents" :key="a.id" class="agent-card">
          <div class="kf-flex" style="justify-content:space-between;margin-bottom:10px">
            <div>
              <b style="font-size:14px">{{ a.name }}</b>
              <div class="kf-muted kf-mono" style="font-size:11.5px">{{ a.hostname || a.os || '—' }} · {{ a.arch || '—' }}</div>
            </div>
            <span class="mon-status">
              <i class="kf-status-dot" :class="a.status === 'disabled' ? 'failed' : a.online ? 'succeeded' : 'idle'" />
              <span>{{ a.status === 'disabled' ? '已禁用' : a.online ? '在线' : '离线' }}</span>
            </span>
          </div>

          <template v-if="a.metrics && a.metrics.mem_total_bytes > 0">
            <div class="metric-row">
              <div class="metric-head"><span>CPU</span><b class="kf-num">{{ Number(a.metrics.cpu_percent || 0).toFixed(1) }}%</b></div>
              <div class="metric-track"><div class="metric-fill" :style="{ width: `${Math.min(100, a.metrics.cpu_percent || 0)}%`, background: barColor(Number(a.metrics.cpu_percent || 0)) }" /></div>
            </div>
            <div class="metric-row">
              <div class="metric-head">
                <span>内存</span>
                <b class="kf-num">{{ pct(a.metrics.mem_used_bytes, a.metrics.mem_total_bytes) }}% <span class="kf-muted" style="font-weight:400">({{ fmtBytes(a.metrics.mem_used_bytes) }} / {{ fmtBytes(a.metrics.mem_total_bytes) }})</span></b>
              </div>
              <div class="metric-track"><div class="metric-fill" :style="{ width: `${pct(a.metrics.mem_used_bytes, a.metrics.mem_total_bytes)}%`, background: barColor(pct(a.metrics.mem_used_bytes, a.metrics.mem_total_bytes)) }" /></div>
            </div>
            <div class="metric-row">
              <div class="metric-head">
                <span>磁盘</span>
                <b class="kf-num">{{ pct(a.metrics.disk_used_bytes, a.metrics.disk_total_bytes) }}% <span class="kf-muted" style="font-weight:400">({{ fmtBytes(a.metrics.disk_used_bytes) }} / {{ fmtBytes(a.metrics.disk_total_bytes) }})</span></b>
              </div>
              <div class="metric-track"><div class="metric-fill" :style="{ width: `${pct(a.metrics.disk_used_bytes, a.metrics.disk_total_bytes)}%`, background: barColor(pct(a.metrics.disk_used_bytes, a.metrics.disk_total_bytes)) }" /></div>
            </div>
            <div class="agent-meta kf-muted">
              <span>负载(1m)：<b class="kf-num" style="color:var(--kf-ink)">{{ Number(a.metrics.load_avg_1m || 0).toFixed(2) }}</b></span>
              <span>运行：<b style="color:var(--kf-ink)">{{ fmtUptime(a.metrics.uptime_secs) }}</b></span>
              <span>并发：<b class="kf-num" style="color:var(--kf-ink)">{{ a.running_count || 0 }}/{{ a.max_concurrency || 2 }}</b></span>
            </div>
            <div class="kf-muted" style="font-size:11px;margin-top:6px">
              采样：{{ toLocal(a.metrics.sampled_at || a.last_heartbeat_at) }}
            </div>
          </template>
          <div v-else class="kf-muted" style="padding:18px 0;text-align:center;font-size:12.5px">
            {{ a.online ? '等待探针下次心跳上报主机指标…' : '探针当前离线，暂无最新指标' }}
          </div>
        </div>
      </div>
      <n-card v-else size="small">
        <n-empty description="尚未接入 kunai-agent 探针节点，前往「服务器管理 → 探针节点」生成接入命令" size="small">
          <template #extra>
            <n-button size="small" type="primary" @click="router.push('/servers')">前往接入探针</n-button>
          </template>
        </n-empty>
      </n-card>
    </template>

    <!-- 新建/编辑监控弹窗 -->
    <n-modal v-model:show="showModal" style="width:540px;max-width:94vw">
      <n-card :title="editId ? '编辑拨测监控' : '新建拨测监控'" :bordered="false" size="small">
        <n-form label-width="110" size="small">
          <n-form-item v-if="!editId && envFillOptions.length" label="快捷填充">
            <n-select
              :value="pickedEnvId"
              :options="envFillOptions"
              clearable
              placeholder="可选：从已有部署环境的健康检查 URL 填充"
              @update:value="onPickEnv"
            />
          </n-form-item>
          <n-form-item label="监控名称"><n-input v-model:value="form.name" placeholder="如：订单服务 Prod 健康检查" /></n-form-item>
          <n-form-item label="探测协议">
            <n-radio-group v-model:value="form.kind">
              <n-radio value="http">HTTP / HTTPS</n-radio>
              <n-radio value="tcp">TCP 端口</n-radio>
            </n-radio-group>
          </n-form-item>
          <n-form-item label="探测目标">
            <n-input
              v-model:value="form.target"
              class="kf-mono"
              :placeholder="form.kind === 'http' ? 'https://api.example.com/healthz' : '127.0.0.1:5432'"
            />
          </n-form-item>
          <template v-if="form.kind === 'http'">
            <n-form-item label="请求方法与状态">
              <div class="kf-flex" style="width:100%;gap:8px">
                <n-select v-model:value="form.method" :options="[{label:'GET',value:'GET'},{label:'HEAD',value:'HEAD'},{label:'POST',value:'POST'}]" style="width:110px" />
                <n-input-number v-model:value="form.expected_status" :min="0" :max="599" style="width:130px" placeholder="200" />
                <span class="kf-muted" style="font-size:11.5px">0 表示任意 2xx/3xx</span>
              </div>
            </n-form-item>
            <n-form-item label="响应包含关键字">
              <n-input v-model:value="form.expected_contains" placeholder='可选，如 "status":"ok"' class="kf-mono" />
            </n-form-item>
          </template>
          <n-form-item label="探测间隔（秒）">
            <n-input-number v-model:value="form.interval_secs" :min="30" :max="3600" style="width:150px" />
          </n-form-item>
          <n-form-item label="超时与告警阈值">
            <div class="kf-flex" style="gap:10px;align-items:center">
              <n-input-number v-model:value="form.timeout_secs" :min="2" :max="30" style="width:110px" />
              <span class="kf-muted" style="font-size:12px">秒超时 · 连续失败</span>
              <n-input-number v-model:value="form.fail_threshold" :min="1" :max="10" style="width:90px" />
              <span class="kf-muted" style="font-size:12px">次告警</span>
            </div>
          </n-form-item>
          <n-form-item label="立即启用"><n-switch v-model:value="form.enabled" /></n-form-item>
        </n-form>
        <template #footer>
          <div class="kf-flex" style="justify-content:flex-end;gap:8px">
            <n-button size="small" @click="showModal = false">取消</n-button>
            <n-button size="small" type="primary" :loading="saving" @click="saveMonitor">保存</n-button>
          </div>
        </template>
      </n-card>
    </n-modal>

    <!-- 历史曲线与日志抽屉 -->
    <n-drawer v-model:show="showHistory" :width="620">
      <n-drawer-content :title="`拨测历史 · ${historyData?.monitor?.name || ''}`" closable>
        <div v-if="historyLoading" class="kf-muted" style="padding:20px 0">加载中…</div>
        <template v-else-if="historyData">
          <div class="hist-stats">
            <div class="hist-stat">
              <span class="kf-muted">可用率 (SLA)</span>
              <b class="kf-num">{{ historyData.stats?.uptime_pct ?? 100 }}%</b>
            </div>
            <div class="hist-stat">
              <span class="kf-muted">平均耗时</span>
              <b class="kf-num">{{ historyData.stats?.avg_latency_ms ?? 0 }} ms</b>
            </div>
            <div class="hist-stat">
              <span class="kf-muted">P95 耗时</span>
              <b class="kf-num">{{ historyData.stats?.p95_latency_ms ?? 0 }} ms</b>
            </div>
            <div class="hist-stat">
              <span class="kf-muted">样本数</span>
              <b class="kf-num">{{ historyData.stats?.ok_count ?? 0 }} / {{ historyData.stats?.total ?? 0 }}</b>
            </div>
          </div>

          <div v-if="historySeries.length" class="hist-chart">
            <div
              v-for="c in historySeries"
              :key="c.id"
              class="hist-bar"
              :class="c.ok ? 'ok' : 'err'"
              :style="{ height: `${Math.max(10, Math.round((Number(c.latency_ms || 0) / historyMaxLatency) * 100))}%` }"
              :title="`${toLocal(c.checked_at)} · ${c.ok ? '正常' : c.error} · ${c.latency_ms}ms`"
            />
          </div>

          <n-table size="small" :bordered="false" style="margin-top:12px">
            <thead><tr><th>时间</th><th>状态</th><th>状态码</th><th>耗时</th><th>详情</th></tr></thead>
            <tbody>
              <tr v-for="c in (historyData.checks || [])" :key="c.id">
                <td class="kf-muted" style="white-space:nowrap">{{ toLocal(c.checked_at) }}</td>
                <td><n-tag size="tiny" :bordered="false" :type="c.ok ? 'success' : 'error'">{{ c.ok ? '正常' : '失败' }}</n-tag></td>
                <td class="kf-mono">{{ c.status_code || '—' }}</td>
                <td class="kf-num">{{ c.latency_ms }} ms</td>
                <td class="kf-muted" style="word-break:break-word">{{ c.error || 'ok' }}</td>
              </tr>
              <tr v-if="!(historyData.checks || []).length">
                <td colspan="5" class="kf-muted">暂无历史记录</td>
              </tr>
            </tbody>
          </n-table>
        </template>
      </n-drawer-content>
    </n-drawer>
  </div>
</template>

<style scoped>
.mon-kpis {
  display: grid;
  grid-template-columns: repeat(4, minmax(0, 1fr));
  gap: 12px;
  margin-bottom: 14px;
}
.mon-kpi {
  background: var(--kf-surface);
  border: 1px solid var(--kf-border);
  border-radius: var(--kf-radius);
  padding: 12px 16px;
}
.mon-kpi-label { font-size: 12px; color: var(--kf-muted); }
.mon-kpi-val { font-size: 22px; font-weight: 700; margin-top: 4px; color: var(--kf-ink); }
.mon-status { display: inline-flex; align-items: center; gap: 6px; font-size: 12.5px; }

.spark-bars {
  display: flex;
  align-items: flex-end;
  gap: 2px;
  height: 22px;
}
.spark-bar {
  width: 4px;
  border-radius: 2px;
  min-height: 4px;
}
.spark-bar.ok { background: var(--kf-success-ink); opacity: 0.82; }
.spark-bar.err { background: var(--kf-danger-ink); }

.agent-grid {
  display: grid;
  grid-template-columns: repeat(auto-fill, minmax(310px, 1fr));
  gap: 14px;
}
.agent-card {
  background: var(--kf-surface);
  border: 1px solid var(--kf-border);
  border-radius: var(--kf-radius);
  padding: 14px 16px;
}
.metric-row { margin-top: 10px; }
.metric-head { display: flex; justify-content: space-between; font-size: 12px; margin-bottom: 4px; }
.metric-track { height: 7px; border-radius: 999px; background: var(--kf-surface-soft); overflow: hidden; border: 1px solid var(--kf-border); }
.metric-fill { height: 100%; border-radius: 999px; transition: width 0.25s ease; }
.agent-meta {
  display: flex;
  justify-content: space-between;
  font-size: 11.5px;
  margin-top: 12px;
  padding-top: 10px;
  border-top: 1px solid var(--kf-border);
}

.hist-stats { display: grid; grid-template-columns: repeat(4, 1fr); gap: 8px; margin-bottom: 12px; }
.hist-stat {
  background: var(--kf-surface-soft);
  border: 1px solid var(--kf-border);
  border-radius: var(--kf-radius-sm);
  padding: 8px 10px;
  display: flex;
  flex-direction: column;
  gap: 2px;
  font-size: 12px;
}
.hist-stat b { font-size: 15px; color: var(--kf-ink); }
.hist-chart {
  display: flex;
  align-items: flex-end;
  gap: 3px;
  height: 92px;
  padding: 10px;
  background: var(--kf-surface-soft);
  border: 1px solid var(--kf-border);
  border-radius: var(--kf-radius-sm);
}
.hist-bar { flex: 1; min-width: 3px; border-radius: 2px 2px 0 0; }
.hist-bar.ok { background: var(--kf-success-ink); opacity: 0.85; }
.hist-bar.err { background: var(--kf-danger-ink); }
</style>
