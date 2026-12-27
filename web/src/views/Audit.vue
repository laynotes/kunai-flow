<script setup lang="ts">
import { computed, onMounted, ref, watch } from 'vue'
import { useMessage } from 'naive-ui'
import KfTable from '@/components/KfTable.vue'
import { api, errMsg, tokenQuery } from '@/api'
import { session } from '@/store'
import { toLocal } from '@/time'

const message = useMessage()
const actor = ref('')
const result = ref<string | null>(null)
const rows = ref<any[]>([])
const rules = ref<any[]>([])
const deliveries = ref<any[]>([])
const auditForbidden = ref(false)
const showAddRule = ref(false)
const editRuleId = ref<string | null>(null)
const newRule = ref({ name: '', event: 'build.failed', channel: 'webhook', target: '' })
const actionKw = ref('')
const dateRange = ref<[number, number] | null>(null)
const page = ref(1)
const pageSize = 20
const filteredRows = computed(() => rows.value.filter(r => {
  if (actionKw.value.trim() && !String(r.action).toLowerCase().includes(actionKw.value.trim().toLowerCase())) return false
  if (dateRange.value) {
    const t = new Date(String(r.ts).replace(' ', 'T') + 'Z').getTime()
    if (isNaN(t) || t < dateRange.value[0] || t > dateRange.value[1] + 86400000) return false
  }
  return true
}))
const pagedRows = computed(() => filteredRows.value.slice((page.value - 1) * pageSize, page.value * pageSize))
watch([actionKw, dateRange], () => { page.value = 1 })
function shortTarget(t: string) {
  return String(t || '').replace(/[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}/gi, m => m.slice(0, 8) + '…')
}
function copyText(t: string) { navigator.clipboard?.writeText(t); message.success('已复制') }
function openRuleModal(r?: any) {
  editRuleId.value = r?.id || null
  newRule.value = r ? { name: r.name, event: r.event, channel: r.channel, target: r.target } : { name: '', event: 'build.failed', channel: 'webhook', target: '' }
  showAddRule.value = true
}

const resultOptions = [{ label: '成功 ok', value: 'ok' }, { label: '拒绝 denied', value: 'denied' }, { label: '失败 failed', value: 'failed' }]
const eventOptions = [
  { label: '全部事件 (*)', value: '*' },
  { label: '构建失败 (build.failed)', value: 'build.failed' },
  { label: '构建成功 (build.succeeded)', value: 'build.succeeded' },
  { label: '部署失败 (deployment.failed)', value: 'deployment.failed' },
  { label: '部署成功 (deployment.succeeded)', value: 'deployment.succeeded' }
]

const auditCols = [
  { title: '时间', key: 'ts', width: 180 }, { title: '发起人', key: 'actor', width: 160 },
  { title: '动作', key: 'action', width: 180 }, { title: '目标', key: 'target', width: 220 },
  { title: '结果', key: 'result', width: 90 }, { title: '详情', key: 'detail' }
]
const ruleCols = [
  { title: '规则名', key: 'name' }, { title: '事件', key: 'event', width: 200 },
  { title: '通道', key: 'channel', width: 100 }, { title: '目标地址', key: 'target', width: 280 },
  { title: '启用', key: 'enabled', width: 90 }, { title: '操作', key: 'op', width: 170 }
]

async function loadAudit() {
  if (session.role !== 'admin') { auditForbidden.value = true; return }
  try {
    const q: Record<string, string> = {}
    if (actor.value) q.actor = actor.value
    if (result.value) q.result = result.value
    rows.value = await api.get('/audit', q)
  } catch (e) { message.error(errMsg(e)) }
}
async function loadRules() {
  try {
    const [r, d] = await Promise.all([api.get('/alert-rules'), api.get('/alert-deliveries')])
    rules.value = r; deliveries.value = d
  } catch (e) { message.error(errMsg(e)) }
}
async function addRule() {
  try {
    if (editRuleId.value) await api.put(`/alert-rules/${editRuleId.value}`, { ...newRule.value, enabled: true })
    else await api.post('/alert-rules', newRule.value)
    showAddRule.value = false
    editRuleId.value = null
    newRule.value = { name: '', event: 'build.failed', channel: 'webhook', target: '' }
    message.success('告警规则已保存')
    loadRules()
  } catch (e) { message.error(errMsg(e)) }
}
async function toggleRule(r: any, enabled: boolean) {
  try {
    await api.put(`/alert-rules/${r.id}`, { name: r.name, event: r.event, channel: r.channel, target: r.target, enabled })
    r.enabled = enabled
  } catch (e) { message.error(errMsg(e)) }
}
async function testRule(r: any) {
  try { await api.post(`/alert-rules/${r.id}/test`); message.success('测试告警已投递'); loadRules() }
  catch (e) { message.error(errMsg(e)); loadRules() }
}
async function delRule(r: any) {
  try { await api.del(`/alert-rules/${r.id}`); loadRules() } catch (e) { message.error(errMsg(e)) }
}
onMounted(() => { loadAudit(); loadRules() })
</script>

<template>
  <div class="kf-page">
    <div class="kf-head">
      <div><h1 class="kf-title">审计与告警</h1><div class="kf-sub">全量操作留痕（登录、触发、审批、回滚、凭据） · Webhook 实时告警</div></div>
      <div class="kf-flex">
        <n-button size="small" @click="openRuleModal()">新增告警规则</n-button>
        <a v-if="session.role === 'admin'" :href="`/api/audit/export?token=${tokenQuery()}`"><n-button size="small">导出审计 CSV</n-button></a>
      </div>
    </div>

    <n-card size="small" title="审计日志" style="margin-bottom:14px">
      <template v-if="!auditForbidden">
        <div class="kf-flex" style="margin-bottom:12px">
          <n-input v-model:value="actor" placeholder="按发起人筛选" size="small" clearable style="width:170px" @keyup.enter="page = 1; loadAudit()" />
          <n-input v-model:value="actionKw" placeholder="按动作筛选（如 build / deploy）" size="small" clearable style="width:210px" />
          <n-select v-model:value="result" :options="resultOptions" clearable placeholder="全部结果" size="small" style="width:130px" @update:value="page = 1; loadAudit()" />
          <n-date-picker v-model:value="dateRange" type="daterange" size="small" clearable style="width:240px" />
          <n-button size="small" @click="page = 1; loadAudit()">查询</n-button>
          <span class="kf-muted">共 {{ filteredRows.length }} 条</span>
        </div>
        <KfTable :columns="auditCols" :data="pagedRows">
          <template #cell-ts="{ row }">{{ toLocal(row.ts) }}</template>
          <template #cell-target="{ row }">
            <span class="kf-mono">{{ shortTarget(row.target) }}</span>
            <n-button size="tiny" text type="primary" style="margin-left:4px" title="复制完整目标" @click="copyText(row.target)">复制</n-button>
          </template>
          <template #cell-result="{ row }">
            <n-tag size="small" :bordered="false" :type="row.result === 'ok' ? 'success' : row.result === 'denied' ? 'warning' : 'error'">{{ row.result }}</n-tag>
          </template>
          <template #cell-detail="{ row }">{{ row.detail || '—' }}</template>
        </KfTable>
        <div v-if="filteredRows.length > pageSize" style="display:flex;justify-content:flex-end;margin-top:12px">
          <n-pagination v-model:page="page" :page-size="pageSize" :item-count="filteredRows.length" size="small" />
        </div>
      </template>
      <n-empty v-else description="审计日志仅管理员（admin）可见" size="small" />
    </n-card>

    <n-card size="small" style="margin-bottom:14px">
      <template #header><div class="kf-flex"><b>告警规则（真实 Webhook 投递）</b></div></template>
      <KfTable :columns="ruleCols" :data="rules" empty="暂无告警规则">
        <template #cell-enabled="{ row }"><n-switch :value="row.enabled" size="small" @update:value="(v: boolean) => toggleRule(row, v)" /></template>
        <template #cell-op="{ row }">
          <div class="kf-flex" style="gap:4px">
            <n-button size="tiny" text type="primary" @click="openRuleModal(row)">编辑</n-button>
            <n-button size="tiny" text type="primary" @click="testRule(row)">测试发送</n-button>
            <n-button size="tiny" text type="error" @click="delRule(row)">删除</n-button>
          </div>
        </template>
      </KfTable>
    </n-card>

    <n-card size="small" title="最近告警投递记录">
      <KfTable :columns="[
        { title: '时间', key: 'ts', width: 180 }, { title: '事件', key: 'event', width: 190 },
        { title: '状态', key: 'status', width: 100 }, { title: '详情', key: 'detail' }
      ]" :data="deliveries.map((d: any) => ({ ...d, ts: toLocal(d.ts) }))" empty="暂无投递记录">
        <template #cell-status="{ row }">
          <n-tag size="small" :bordered="false" :type="row.status === 'sent' ? 'success' : 'warning'">{{ row.status }}</n-tag>
        </template>
      </KfTable>
    </n-card>

    <n-modal v-model:show="showAddRule" style="width:480px">
      <n-card :title="editRuleId ? '编辑告警规则' : '新增告警规则'" :bordered="false" size="small">
        <n-form label-width="90" size="small">
          <n-form-item label="名称"><n-input v-model:value="newRule.name" placeholder="构建失败通知" /></n-form-item>
          <n-form-item label="事件"><n-select v-model:value="newRule.event" :options="eventOptions" /></n-form-item>
          <n-form-item label="目标地址"><n-input v-model:value="newRule.target" placeholder="https://... 接收 JSON POST 的地址" /></n-form-item>
        </n-form>
        <template #footer><div class="kf-flex" style="justify-content:flex-end">
          <n-button size="small" @click="showAddRule = false">取消</n-button><n-button size="small" type="primary" @click="addRule">保存</n-button>
        </div></template>
      </n-card>
    </n-modal>
  </div>
</template>
