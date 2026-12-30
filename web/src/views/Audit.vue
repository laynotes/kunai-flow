<script setup lang="ts">
import { computed, onMounted, ref, watch } from 'vue'
import { useMessage } from 'naive-ui'
import KfTable from '@/components/common/KfTable.vue'
import { api, downloadWithTicket, errMsg } from '@/api'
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
const hasSavedSecret = ref(false)
const clearSecret = ref(false)
const newRule = ref({ name: '', event: 'build.failed', channel: 'feishu', target: '', secret: '' })
const actionKw = ref('')
const dateRange = ref<[number, number] | null>(null)
const page = ref(1)
const pageSize = 20

// SMTP 邮件通知配置
const showSmtpModal = ref(false)
const smtpSaving = ref(false)
const smtpTesting = ref(false)
const smtpTestTo = ref('')
const smtpHasPassword = ref(false)
const smtpClearPassword = ref(false)
const smtpLoaded = ref(false)
const smtpForm = ref({
  enabled: false,
  host: '',
  port: 587 as number | null,
  security: 'starttls',
  username: '',
  password: '',
  from_addr: '',
  from_name: 'KunAIFlow',
  updated_at: '',
})

const smtpSecurityOptions = [
  { label: 'STARTTLS（推荐 · 587）', value: 'starttls' },
  { label: 'SSL / TLS（隐式加密 · 465）', value: 'tls' },
  { label: '无加密明文（内网 · 25）', value: 'none' },
]

function onSmtpSecurityChange(sec: string) {
  smtpForm.value.security = sec
  if (!smtpForm.value.port || [25, 465, 587].includes(smtpForm.value.port)) {
    smtpForm.value.port = sec === 'tls' ? 465 : sec === 'none' ? 25 : 587
  }
}

async function loadSmtpConfig() {
  try {
    const cfg = await api.get('/smtp/config')
    smtpForm.value = {
      enabled: !!cfg.enabled,
      host: cfg.host || '',
      port: cfg.port || 587,
      security: cfg.security || 'starttls',
      username: cfg.username || '',
      password: '',
      from_addr: cfg.from_addr || '',
      from_name: cfg.from_name || 'KunAIFlow',
      updated_at: cfg.updated_at || '',
    }
    smtpHasPassword.value = !!cfg.has_password
    smtpClearPassword.value = false
    smtpLoaded.value = true
  } catch (e) {
    message.error(errMsg(e))
  }
}

function openSmtpModal() {
  smtpForm.value.password = ''
  smtpClearPassword.value = false
  showSmtpModal.value = true
  loadSmtpConfig()
}

async function saveSmtpConfig() {
  if (smtpForm.value.enabled && (!smtpForm.value.host.trim() || !smtpForm.value.from_addr.trim())) {
    return message.warning('启用邮件通知时请填写 SMTP 主机和发件人邮箱')
  }
  smtpSaving.value = true
  try {
    const res = await api.put('/smtp/config', {
      enabled: smtpForm.value.enabled,
      host: smtpForm.value.host.trim(),
      port: smtpForm.value.port || 587,
      security: smtpForm.value.security,
      username: smtpForm.value.username.trim(),
      password: smtpForm.value.password || undefined,
      clear_password: smtpClearPassword.value || undefined,
      from_addr: smtpForm.value.from_addr.trim(),
      from_name: smtpForm.value.from_name.trim() || 'KunAIFlow',
    })
    smtpHasPassword.value = !!res.has_password
    smtpForm.value.password = ''
    smtpClearPassword.value = false
    smtpForm.value.updated_at = res.updated_at || ''
    message.success('SMTP 配置已加密保存')
  } catch (e) {
    message.error(errMsg(e))
  } finally {
    smtpSaving.value = false
  }
}

async function sendTestEmail() {
  if (!smtpTestTo.value.trim()) return message.warning('请输入测试收件人邮箱')
  smtpTesting.value = true
  try {
    const res = await api.post('/smtp/test', { to: smtpTestTo.value.trim() })
    message.success(res.detail || '测试邮件已发送')
    loadRules()
  } catch (e) {
    message.error(errMsg(e))
    loadRules()
  } finally {
    smtpTesting.value = false
  }
}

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
  hasSavedSecret.value = !!r?.has_secret
  clearSecret.value = false
  newRule.value = r
    ? { name: r.name, event: r.event, channel: r.channel, target: r.target, secret: '' }
    : { name: '', event: 'build.failed', channel: 'feishu', target: '', secret: '' }
  showAddRule.value = true
}

const channelOptions = [
  { label: '飞书机器人（卡片 + 签名）', value: 'feishu' },
  { label: '钉钉机器人（Markdown + 加签）', value: 'dingtalk' },
  { label: '企业微信机器人（Markdown）', value: 'wecom' },
  { label: '邮件通知（SMTP HTML 卡片）', value: 'email' },
  { label: '通用 Webhook（JSON + HMAC）', value: 'webhook' },
]
const channelMeta: Record<string, { label: string; type: 'info' | 'warning' | 'success' | 'primary' | 'default' }> = {
  feishu: { label: '飞书', type: 'info' },
  dingtalk: { label: '钉钉', type: 'warning' },
  wecom: { label: '企业微信', type: 'success' },
  email: { label: '邮件', type: 'primary' },
  webhook: { label: 'Webhook', type: 'default' },
}
const targetLabel = computed(() => newRule.value.channel === 'email' ? '收件人邮箱' : 'Webhook 地址')
const targetPlaceholder = computed(() => {
  switch (newRule.value.channel) {
    case 'feishu': return 'https://open.feishu.cn/open-apis/bot/v2/hook/...'
    case 'dingtalk': return 'https://oapi.dingtalk.com/robot/send?access_token=...'
    case 'wecom': return 'https://qyapi.weixin.qq.com/cgi-bin/webhook/send?key=...'
    case 'email': return 'ops@example.com, dev@example.com（多个用逗号分隔）'
    default: return 'https://... 接收 JSON POST 的地址'
  }
})
const secretLabel = computed(() => {
  if (newRule.value.channel === 'feishu' || newRule.value.channel === 'dingtalk') return '加签密钥（可选）'
  if (newRule.value.channel === 'webhook') return 'HMAC 密钥（可选）'
  return '密钥（无需）'
})

const resultOptions = [{ label: '成功 ok', value: 'ok' }, { label: '拒绝 denied', value: 'denied' }, { label: '失败 failed', value: 'failed' }]
const eventOptions = [
  { label: '全部事件 (*)', value: '*' },
  { label: '构建失败 (build.failed)', value: 'build.failed' },
  { label: '构建成功 (build.succeeded)', value: 'build.succeeded' },
  { label: '部署失败 (deployment.failed)', value: 'deployment.failed' },
  { label: '部署成功 (deployment.succeeded)', value: 'deployment.succeeded' },
  { label: '触发自动回滚 (deployment.auto_rollback)', value: 'deployment.auto_rollback' },
  { label: '待人工审批 (approval.pending)', value: 'approval.pending' },
  { label: '服务拨测告警 (monitor.down)', value: 'monitor.down' },
  { label: '服务拨测恢复 (monitor.recovered)', value: 'monitor.recovered' },
]

const auditCols = [
  { title: '时间', key: 'ts', width: 180 }, { title: '发起人', key: 'actor', width: 160 },
  { title: '动作', key: 'action', width: 180 }, { title: '目标', key: 'target', width: 248 },
  { title: '结果', key: 'result', width: 90 }, { title: '详情', key: 'detail' }
]
const ruleCols = [
  { title: '规则名', key: 'name' }, { title: '事件', key: 'event', width: 220 },
  { title: '通道', key: 'channel', width: 110 }, { title: '目标地址 / 收件人', key: 'target', width: 280 },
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
  if (!newRule.value.name.trim()) return message.warning('请填写规则名称')
  if (!newRule.value.target.trim()) return message.warning(newRule.value.channel === 'email' ? '请填写收件人邮箱' : '请填写目标 Webhook 地址')
  try {
    const payload: any = {
      name: newRule.value.name.trim(),
      event: newRule.value.event,
      channel: newRule.value.channel,
      target: newRule.value.target.trim(),
      enabled: true,
      secret: newRule.value.channel === 'email' ? undefined : (newRule.value.secret.trim() || undefined),
      clear_secret: newRule.value.channel === 'email' ? undefined : (clearSecret.value || undefined),
    }
    if (editRuleId.value) await api.put(`/alert-rules/${editRuleId.value}`, payload)
    else await api.post('/alert-rules', payload)
    showAddRule.value = false
    editRuleId.value = null
    clearSecret.value = false
    newRule.value = { name: '', event: 'build.failed', channel: 'feishu', target: '', secret: '' }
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
onMounted(() => { loadAudit(); loadRules(); loadSmtpConfig() })
</script>

<template>
  <div class="kf-page">
    <div class="kf-head">
      <div><h1 class="kf-title">审计与告警</h1></div>
      <div class="kf-flex">
        <n-button size="small" @click="openSmtpModal">
          邮件 SMTP 配置
          <n-tag v-if="smtpLoaded" size="tiny" :bordered="false" :type="smtpForm.enabled ? 'success' : 'default'" style="margin-left:6px">
            {{ smtpForm.enabled ? '已启用' : '未启用' }}
          </n-tag>
        </n-button>
        <n-button size="small" type="primary" @click="openRuleModal()">新增告警规则</n-button>
        <n-button v-if="session.role === 'admin'" size="small" @click="downloadWithTicket('/api/audit/export')">导出审计 CSV</n-button>
      </div>
    </div>

    <n-card size="small" title="审计日志" style="margin-bottom:14px">
      <template v-if="!auditForbidden">
        <div class="kf-flex" style="margin-bottom:12px">
          <n-input v-model:value="actor" placeholder="按发起人筛选" size="small" clearable style="width:170px" @keyup.enter="page = 1; loadAudit()" />
          <n-input v-model:value="actionKw" placeholder="按动作筛选（如 build / deploy / monitor）" size="small" clearable style="width:230px" />
          <n-select v-model:value="result" :options="resultOptions" clearable placeholder="全部结果" size="small" style="width:130px" @update:value="page = 1; loadAudit()" />
          <n-date-picker v-model:value="dateRange" type="daterange" size="small" clearable style="width:240px" />
          <n-button size="small" @click="page = 1; loadAudit()">查询</n-button>
          <span class="kf-muted">共 {{ filteredRows.length }} 条</span>
        </div>
        <KfTable :columns="auditCols" :data="pagedRows">
          <template #cell-ts="{ row }">{{ toLocal(row.ts) }}</template>
          <template #cell-target="{ row }">
            <div style="display:inline-flex;align-items:center;gap:6px;max-width:100%;white-space:nowrap">
              <span class="kf-mono" style="overflow:hidden;text-overflow:ellipsis;white-space:nowrap" :title="row.target">{{ shortTarget(row.target) }}</span>
              <n-button size="tiny" text type="primary" style="flex-shrink:0" title="复制完整目标" @click="copyText(row.target)">复制</n-button>
            </div>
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
      <template #header><div class="kf-flex"><b>告警规则（飞书 / 钉钉 / 企业微信 / 邮件 / Webhook）</b></div></template>
      <KfTable :columns="ruleCols" :data="rules" empty="暂无告警规则">
        <template #cell-channel="{ row }">
          <n-tag size="small" :bordered="false" :type="channelMeta[row.channel]?.type || 'default'">
            {{ channelMeta[row.channel]?.label || row.channel }}
          </n-tag>
          <n-tag v-if="row.has_secret" size="tiny" :bordered="false" style="margin-left:4px">已加签</n-tag>
        </template>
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
        { title: '时间', key: 'ts', width: 180 }, { title: '通道', key: 'channel', width: 100 },
        { title: '事件', key: 'event', width: 210 }, { title: '状态', key: 'status', width: 100 },
        { title: '详情', key: 'detail' }
      ]" :data="deliveries.map((d: any) => ({ ...d, ts: toLocal(d.ts) }))" empty="暂无投递记录">
        <template #cell-channel="{ row }">
          <n-tag size="tiny" :bordered="false" :type="channelMeta[row.channel]?.type || 'default'">
            {{ channelMeta[row.channel]?.label || row.channel }}
          </n-tag>
        </template>
        <template #cell-status="{ row }">
          <n-tag size="small" :bordered="false" :type="row.status === 'sent' ? 'success' : 'warning'">{{ row.status }}</n-tag>
        </template>
      </KfTable>
    </n-card>

    <!-- 告警规则弹窗 -->
    <n-modal v-model:show="showAddRule" style="width:540px;max-width:94vw">
      <n-card :title="editRuleId ? '编辑告警规则' : '新增告警规则'" :bordered="false" size="small">
        <n-form label-width="115" size="small">
          <n-form-item label="规则名称"><n-input v-model:value="newRule.name" placeholder="构建失败通知群 / 拨测告警邮件" /></n-form-item>
          <n-form-item label="通知通道"><n-select v-model:value="newRule.channel" :options="channelOptions" /></n-form-item>
          <n-form-item label="订阅事件"><n-select v-model:value="newRule.event" :options="eventOptions" /></n-form-item>
          <n-form-item :label="targetLabel"><n-input v-model:value="newRule.target" :placeholder="targetPlaceholder" /></n-form-item>
          <n-alert v-if="newRule.channel === 'email'" type="info" :bordered="false" style="margin-bottom:8px">
            使用团队全局 SMTP 服务器发送 HTML 邮件卡片。
            <span v-if="!smtpForm.enabled" style="color:var(--kf-warn-ink)">当前 SMTP 尚未启用，请先点击右上角「邮件 SMTP 配置」。</span>
          </n-alert>
          <n-form-item v-else-if="newRule.channel !== 'wecom'" :label="secretLabel">
            <div style="width:100%">
              <n-input
                v-model:value="newRule.secret"
                type="password"
                show-password-on="click"
                :disabled="clearSecret"
                :placeholder="hasSavedSecret ? '已加密保存，留空保留原密钥' : '可选：机器人安全加签密钥'"
              />
              <n-checkbox v-if="hasSavedSecret" v-model:checked="clearSecret" size="small" style="margin-top:6px">
                保存后清除已存密钥
              </n-checkbox>
            </div>
          </n-form-item>
        </n-form>
        <template #footer><div class="kf-flex" style="justify-content:flex-end">
          <n-button size="small" @click="showAddRule = false">取消</n-button><n-button size="small" type="primary" @click="addRule">保存</n-button>
        </div></template>
      </n-card>
    </n-modal>

    <!-- 邮件 SMTP 配置弹窗 -->
    <n-modal v-model:show="showSmtpModal" style="width:560px;max-width:94vw">
      <n-card title="邮件通知 (SMTP) 配置" :bordered="false" size="small">
        <n-alert v-if="session.role !== 'admin'" type="warning" :bordered="false" style="margin-bottom:12px">
          当前角色为 {{ session.role }}，仅管理员（admin）可修改 SMTP 配置或发送测试邮件。
        </n-alert>
        <n-form label-width="115" size="small">
          <n-form-item label="启用邮件通知">
            <n-switch v-model:value="smtpForm.enabled" :disabled="session.role !== 'admin'" />
          </n-form-item>
          <n-form-item label="SMTP 主机">
            <n-input v-model:value="smtpForm.host" :disabled="session.role !== 'admin'" placeholder="smtp.feishu.cn / smtp.qq.com / smtp.exmail.qq.com" class="kf-mono" />
          </n-form-item>
          <n-form-item label="连接与端口">
            <div class="kf-flex" style="width:100%;gap:8px">
              <n-select
                :value="smtpForm.security"
                :options="smtpSecurityOptions"
                :disabled="session.role !== 'admin'"
                style="flex:1"
                @update:value="onSmtpSecurityChange"
              />
              <n-input-number
                v-model:value="smtpForm.port"
                :min="1"
                :max="65535"
                :disabled="session.role !== 'admin'"
                style="width:110px"
              />
            </div>
          </n-form-item>
          <n-form-item label="SMTP 账号">
            <n-input v-model:value="smtpForm.username" :disabled="session.role !== 'admin'" placeholder="可选，通常为发件邮箱账号" autocomplete="off" />
          </n-form-item>
          <n-form-item label="密码 / 授权码">
            <div style="width:100%">
              <n-input
                v-model:value="smtpForm.password"
                type="password"
                show-password-on="click"
                autocomplete="new-password"
                :disabled="session.role !== 'admin' || smtpClearPassword"
                :placeholder="smtpHasPassword ? '已 AES-256-GCM 加密保存，留空保留原值' : 'SMTP 登录密码或邮箱授权码'"
              />
              <n-checkbox v-if="smtpHasPassword && session.role === 'admin'" v-model:checked="smtpClearPassword" size="small" style="margin-top:6px">
                保存后清除已存密码
              </n-checkbox>
            </div>
          </n-form-item>
          <n-form-item label="发件人邮箱">
            <n-input v-model:value="smtpForm.from_addr" :disabled="session.role !== 'admin'" placeholder="noreply@example.com" class="kf-mono" />
          </n-form-item>
          <n-form-item label="发件人显示名">
            <n-input v-model:value="smtpForm.from_name" :disabled="session.role !== 'admin'" placeholder="KunAIFlow" />
          </n-form-item>
        </n-form>

        <div style="margin-top:12px;padding-top:12px;border-top:1px solid var(--kf-border)">
          <div class="kf-muted" style="font-size:12px;margin-bottom:6px">保存配置后，可发送一封测试邮件验证连通性（支持逗号分隔多个邮箱）</div>
          <div class="kf-flex" style="gap:8px">
            <n-input v-model:value="smtpTestTo" size="small" placeholder="test@example.com" style="flex:1" :disabled="session.role !== 'admin'" />
            <n-button size="small" :loading="smtpTesting" :disabled="session.role !== 'admin'" @click="sendTestEmail">发送测试邮件</n-button>
          </div>
        </div>

        <template #footer>
          <div class="kf-flex" style="justify-content:space-between;width:100%">
            <span class="kf-muted" style="font-size:11.5px">{{ smtpForm.updated_at ? `上次更新：${toLocal(smtpForm.updated_at)}` : '尚未保存过配置' }}</span>
            <div class="kf-flex" style="gap:8px">
              <n-button size="small" @click="showSmtpModal = false">关闭</n-button>
              <n-button v-if="session.role === 'admin'" size="small" type="primary" :loading="smtpSaving" @click="saveSmtpConfig">保存配置</n-button>
            </div>
          </div>
        </template>
      </n-card>
    </n-modal>
  </div>
</template>
