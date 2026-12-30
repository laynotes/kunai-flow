<script setup lang="ts">
import { computed, onMounted, ref } from 'vue'
import { useRouter } from 'vue-router'
import { useDialog, useMessage } from 'naive-ui'
import { api, errMsg } from '@/api'
import { confirmDialog } from '@/confirm'
import { session } from '@/store'
import { toLocal } from '@/time'

const router = useRouter()
const message = useMessage()
const dialog = useDialog()
const activeTab = ref<'servers' | 'agents'>('servers')

// ---- 主机凭据（SSH / SFTP / FTP）----
const servers = ref<any[]>([])
const loading = ref(false)
const showModal = ref(false)
const editId = ref<string | null>(null)
const saving = ref(false)
const testing = ref<string | null>(null)
const testResult = ref<{ name: string; detail: string } | null>(null)
const showTest = ref(false)
const form = ref({ name: '', protocol: 'ssh', host: '', port: 22 as number | null, username: '', password: '', remote_dir: '' })

// ---- 探针节点（Agent）----
const agents = ref<any[]>([])
const agentsLoading = ref(false)
const showEnroll = ref(false)
const enrolling = ref(false)
const enrollForm = ref({ name: '', labels: '' })
const enrollResult = ref<any>(null)
const enrollOsTab = ref<'windows' | 'linux' | 'macos'>('windows')
const enrollPluginOnly = ref(false)
const showAgentDetail = ref(false)
const detailAgent = ref<any>(null)
const probingId = ref<string | null>(null)
const showEditAgent = ref(false)
const editAgentId = ref<string | null>(null)
const savingAgent = ref(false)
const editAgentForm = ref({ name: '', labels: '', max_concurrency: 2 as number | null, disabled: false })

const enrollCommand = computed(() => {
  const r = enrollResult.value
  if (!r?.commands) return ''
  if (enrollOsTab.value === 'windows') {
    return enrollPluginOnly.value ? r.commands.plugin_only_windows : r.commands.windows
  }
  return enrollPluginOnly.value ? r.commands.plugin_only_linux : r.commands.linux
})

async function loadServers() {
  loading.value = true
  try { servers.value = await api.get('/servers') }
  catch (e) { message.error(errMsg(e)) }
  finally { loading.value = false }
}
async function loadAgents() {
  agentsLoading.value = true
  try { agents.value = await api.get('/agents') }
  catch (e) { message.error(errMsg(e)) }
  finally { agentsLoading.value = false }
}
function refreshCurrent() {
  if (activeTab.value === 'servers') loadServers()
  else loadAgents()
}

function openNew() {
  editId.value = null
  form.value = { name: '', protocol: 'ssh', host: '', port: 22, username: '', password: '', remote_dir: '' }
  showModal.value = true
}
function openEdit(s: any) {
  editId.value = s.id
  form.value = { name: s.name, protocol: s.protocol === 'sftp' ? 'ssh' : s.protocol, host: s.host, port: s.port, username: s.username, password: '', remote_dir: s.remote_dir || '' }
  showModal.value = true
}
async function save() {
  if (!form.value.name.trim() || !form.value.host.trim() || !form.value.username.trim()) return message.warning('请填写名称、主机和用户名')
  if (!editId.value && !form.value.password.trim()) return message.warning('请填写登录密码（加密保存）')
  saving.value = true
  try {
    const body = { ...form.value, port: form.value.port || (form.value.protocol === 'ftp' ? 21 : 22) }
    if (editId.value) await api.put(`/servers/${editId.value}`, body)
    else await api.post('/servers', body)
    showModal.value = false
    message.success(editId.value ? '服务器已更新' : '服务器已添加，密码已加密保存')
    loadServers()
  } catch (e) { message.error(errMsg(e)) } finally { saving.value = false }
}
async function del(s: any) {
  if (!await confirmDialog(dialog, { title: '删除服务器', content: `确认删除服务器「${s.name}」？引用它的上传步骤需要重新选择目标。`, positiveText: '确认删除', negativeText: '取消' })) return
  try { await api.del(`/servers/${s.id}`); message.success('已删除'); loadServers() }
  catch (e) { message.error(errMsg(e)) }
}
async function test(s: any) {
  testing.value = s.id
  try {
    const r = await api.post(`/servers/${s.id}/test`, {})
    message.success(`「${s.name}」连接成功`)
    testResult.value = { name: s.name, detail: r.detail || '连接成功' }
    showTest.value = true
  } catch (e) { message.error(`「${s.name}」连接失败：${errMsg(e)}`) }
  finally { testing.value = null }
}

// ---- 探针操作 ----
function openEnroll() {
  enrollForm.value = { name: '', labels: '' }
  enrollResult.value = null
  enrollPluginOnly.value = false
  enrollOsTab.value = 'windows'
  showEnroll.value = true
}
async function submitEnroll() {
  if (!enrollForm.value.name.trim()) return message.warning('请填写探针名称')
  enrolling.value = true
  try {
    const labels = enrollForm.value.labels.split(/[,，;\s]+/).map(s => s.trim()).filter(Boolean)
    enrollResult.value = await api.post('/agents/enroll-token', { name: enrollForm.value.name.trim(), labels })
    message.success('已生成一次性接入令牌（15 分钟有效）')
  } catch (e) { message.error(errMsg(e)) }
  finally { enrolling.value = false }
}
async function copyText(txt: string, label = '已复制') {
  try { await navigator.clipboard.writeText(txt); message.success(label) }
  catch { message.warning('复制失败，请手动选中复制') }
}
function openAgentDetail(a: any) {
  detailAgent.value = a
  showAgentDetail.value = true
}
async function probeAgent(a: any) {
  probingId.value = a.id
  try {
    await api.post(`/agents/${a.id}/probe`, {})
    message.success(`「${a.name}」探测已刷新`)
    await loadAgents()
    if (detailAgent.value?.id === a.id) {
      detailAgent.value = agents.value.find(x => x.id === a.id) || detailAgent.value
    }
  } catch (e) { message.error(errMsg(e)) }
  finally { probingId.value = null }
}
function openEditAgent(a: any) {
  editAgentId.value = a.id
  editAgentForm.value = {
    name: a.name,
    labels: (a.labels || []).join(', '),
    max_concurrency: a.max_concurrency || 2,
    disabled: a.status === 'disabled',
  }
  showEditAgent.value = true
}
async function saveAgent() {
  if (!editAgentId.value || !editAgentForm.value.name.trim()) return message.warning('请填写探针名称')
  savingAgent.value = true
  try {
    const labels = editAgentForm.value.labels.split(/[,，;\s]+/).map(s => s.trim()).filter(Boolean)
    await api.put(`/agents/${editAgentId.value}`, {
      name: editAgentForm.value.name.trim(),
      labels,
      max_concurrency: editAgentForm.value.max_concurrency || 2,
      disabled: editAgentForm.value.disabled,
    })
    showEditAgent.value = false
    message.success('探针配置已更新')
    loadAgents()
  } catch (e) { message.error(errMsg(e)) }
  finally { savingAgent.value = false }
}
async function toggleAgentDisabled(a: any) {
  const next = a.status !== 'disabled'
  if (next && !await confirmDialog(dialog, { title: '禁用探针', content: `确认禁用探针「${a.name}」？禁用后将立即断开连接并中止其正在执行的任务。`, positiveText: '确认禁用', negativeText: '取消' })) return
  try {
    await api.put(`/agents/${a.id}`, { disabled: next })
    message.success(next ? '探针已禁用' : '探针已启用，等待重新上线')
    loadAgents()
  } catch (e) { message.error(errMsg(e)) }
}
async function delAgent(a: any) {
  if (!await confirmDialog(dialog, { title: '删除探针', content: `确认删除探针「${a.name}」？删除后其本地 Token 将失效。`, positiveText: '确认删除', negativeText: '取消' })) return
  try {
    await api.del(`/agents/${a.id}`)
    message.success('已删除')
    loadAgents()
  } catch (e) { message.error(errMsg(e)) }
}

function osLabel(os: string) {
  if (!os) return '—'
  if (os === 'windows') return 'Windows'
  if (os === 'darwin') return 'macOS'
  if (os === 'linux') return 'Linux'
  return os
}

function metricPct(used: number, total: number): number {
  if (!total || total <= 0) return 0
  return Math.min(100, Math.max(0, Number(((used / total) * 100).toFixed(1))))
}
function metricColor(p: number): string {
  if (p >= 85) return 'var(--kf-danger-ink)'
  if (p >= 65) return 'var(--kf-warn-ink)'
  return 'var(--kf-success-ink)'
}
function fmtBytes(b: number): string {
  if (!b || b <= 0) return '0 B'
  const units = ['B', 'KB', 'MB', 'GB', 'TB']
  let v = b; let i = 0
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

onMounted(() => { loadServers(); loadAgents() })
</script>

<template>
  <div class="kf-page">
    <div class="kf-head">
      <div>
        <h1 class="kf-title">服务器与探针</h1>
      </div>
      <div class="kf-flex" style="gap:8px">
        <n-button size="small" :loading="activeTab === 'servers' ? loading : agentsLoading" @click="refreshCurrent">刷新</n-button>
        <n-button v-if="activeTab === 'servers'" size="small" type="primary" @click="openNew">+ 新建服务器</n-button>
        <n-button v-else size="small" type="primary" @click="openEnroll">+ 接入探针</n-button>
      </div>
    </div>

    <n-tabs v-model:value="activeTab" type="line" style="margin-bottom:12px">
      <n-tab name="servers">主机凭据（SSH/SFTP · FTP）</n-tab>
      <n-tab name="agents">
        探针节点（Agent）
        <n-tag v-if="agents.filter(a => a.online).length" size="tiny" :bordered="false" type="success" style="margin-left:6px">
          {{ agents.filter(a => a.online).length }} 在线
        </n-tag>
      </n-tab>
    </n-tabs>

    <n-card v-if="activeTab === 'servers'" size="small">
      <n-table :bordered="false" :single-line="false" size="small">
        <thead><tr><th>名称</th><th>协议</th><th>主机</th><th>用户名</th><th>默认远端目录</th><th>凭据</th><th>创建时间</th><th style="text-align:right">操作</th></tr></thead>
        <tbody>
          <tr v-for="s in servers" :key="s.id">
            <td><b>{{ s.name }}</b></td>
            <td><n-tag size="tiny" :bordered="false" :type="s.protocol === 'ftp' ? 'info' : 'success'">{{ s.protocol === 'ftp' ? 'FTP' : 'SSH / SFTP' }}</n-tag></td>
            <td class="kf-mono">{{ s.host }}:{{ s.port }}</td>
            <td>{{ s.username }}</td>
            <td class="kf-mono kf-muted">{{ s.remote_dir || '—' }}</td>
            <td><n-tag size="tiny" :bordered="false" :type="s.has_password ? 'success' : 'warning'">{{ s.has_password ? '已加密' : '未配置' }}</n-tag></td>
            <td class="kf-muted">{{ toLocal(s.created_at) }}</td>
            <td style="text-align:right"><span class="row-ops">
              <n-button size="tiny" text type="primary" :loading="testing === s.id" @click="test(s)">测试连接</n-button>
              <n-button size="tiny" text @click="openEdit(s)">编辑</n-button>
              <n-button v-if="session.role === 'admin'" size="tiny" text type="error" @click="del(s)">删除</n-button>
            </span></td>
          </tr>
          <tr v-if="!servers.length"><td colspan="8" class="kf-muted">还没有服务器，点击右上角「+ 新建服务器」添加 SSH / SFTP / FTP 服务器</td></tr>
        </tbody>
      </n-table>
      <div class="kf-muted" style="margin-top:10px">在工作流画布添加「上传产物」节点可上传文件到服务器；在全局配置「执行位置」选「指定服务器（SSH）」可在该服务器上打包执行。</div>
    </n-card>

    <n-card v-else size="small">
      <n-table :bordered="false" :single-line="false" size="small">
        <thead>
          <tr>
            <th>名称</th>
            <th>状态</th>
            <th>系统 / 架构</th>
            <th>安全模式</th>
            <th>标签</th>
            <th>资源监控</th>
            <th>插件</th>
            <th>并发</th>
            <th>最近心跳</th>
            <th style="text-align:right">操作</th>
          </tr>
        </thead>
        <tbody>
          <tr v-for="a in agents" :key="a.id">
            <td>
              <b>{{ a.name }}</b>
              <div v-if="a.hostname" class="kf-muted kf-mono" style="font-size:11px">{{ a.hostname }}</div>
            </td>
            <td>
              <span v-if="a.status === 'disabled'"><n-tag size="tiny" :bordered="false" type="error">已禁用</n-tag></span>
              <span v-else class="ag-status"><i class="kf-status-dot" :class="a.online ? 'succeeded' : 'idle'" />{{ a.online ? '在线' : '离线' }}</span>
            </td>
            <td class="kf-mono">{{ osLabel(a.os) }}<span v-if="a.arch" class="kf-muted"> / {{ a.arch }}</span></td>
            <td>
              <n-tag size="tiny" :bordered="false" :type="a.security_mode === 'plugin_only' ? 'warning' : 'info'">
                {{ a.security_mode === 'plugin_only' ? '仅插件白名单' : '完整模式' }}
              </n-tag>
            </td>
            <td>
              <div class="ag-labels">
                <n-tag v-for="lb in (a.labels || [])" :key="lb" size="tiny" :bordered="false">{{ lb }}</n-tag>
                <span v-if="!(a.labels || []).length" class="kf-muted">—</span>
              </div>
            </td>
            <td>
              <div v-if="a.metrics && a.metrics.mem_total_bytes > 0" class="ag-metrics">
                <n-tag size="tiny" :bordered="false" :type="Number(a.metrics.cpu_percent) >= 85 ? 'error' : 'default'">
                  CPU {{ Number(a.metrics.cpu_percent || 0).toFixed(0) }}%
                </n-tag>
                <n-tag size="tiny" :bordered="false" :type="metricPct(a.metrics.mem_used_bytes, a.metrics.mem_total_bytes) >= 85 ? 'error' : 'default'">
                  内存 {{ metricPct(a.metrics.mem_used_bytes, a.metrics.mem_total_bytes).toFixed(0) }}%
                </n-tag>
                <n-tag size="tiny" :bordered="false" :type="metricPct(a.metrics.disk_used_bytes, a.metrics.disk_total_bytes) >= 85 ? 'error' : 'default'">
                  盘 {{ metricPct(a.metrics.disk_used_bytes, a.metrics.disk_total_bytes).toFixed(0) }}%
                </n-tag>
              </div>
              <span v-else class="kf-muted">—</span>
            </td>
            <td class="kf-num">{{ a.plugin_count || 0 }}</td>
            <td class="kf-num">{{ a.running_count || 0 }} / {{ a.max_concurrency || 2 }}</td>
            <td class="kf-muted">{{ a.last_heartbeat_at ? toLocal(a.last_heartbeat_at) : '—' }}</td>
            <td style="text-align:right"><span class="row-ops">
              <n-button size="tiny" text type="primary" @click="openAgentDetail(a)">详情</n-button>
              <n-button v-if="a.online" size="tiny" text :loading="probingId === a.id" @click="probeAgent(a)">刷新探测</n-button>
              <n-button size="tiny" text @click="openEditAgent(a)">编辑</n-button>
              <n-button size="tiny" text :type="a.status === 'disabled' ? 'success' : 'warning'" @click="toggleAgentDisabled(a)">
                {{ a.status === 'disabled' ? '启用' : '禁用' }}
              </n-button>
              <n-button v-if="session.role === 'admin'" size="tiny" text type="error" @click="delAgent(a)">删除</n-button>
            </span></td>
          </tr>
          <tr v-if="!agents.length">
            <td colspan="10" class="kf-muted">还没有探针节点，点击右上角「+ 接入探针」生成一次性令牌与启动命令（适用于 Windows 打包机、无 SSH 账号或内网机器）</td>
          </tr>
        </tbody>
      </n-table>
      <div class="kf-muted" style="margin-top:10px">
        探针由目标机主动反向连接控制面（WebSocket 出站即可，无需开放 SSH/入站端口）。高敏机器建议启动时加 <code>--security-mode plugin_only</code>，彻底禁止任意 Shell 命令，仅允许调用本地插件目录中的白名单动作。
      </div>
    </n-card>

    <!-- 新建/编辑服务器 -->
    <n-modal v-model:show="showModal" style="width:520px">
      <n-card :title="editId ? '编辑服务器' : '新建服务器'" :bordered="false" size="small">
        <n-form label-width="110" size="small">
          <n-form-item label="名称"><n-input v-model:value="form.name" placeholder="如：测试应用服务器" /></n-form-item>
          <n-form-item label="协议">
            <n-radio-group v-model:value="form.protocol" @update:value="(v: string) => { if (!editId) form.port = v === 'ftp' ? 21 : 22 }">
              <n-radio value="ssh">SSH / SFTP（命令执行 + 文件上传）</n-radio>
              <n-radio value="ftp">FTP（仅文件上传）</n-radio>
            </n-radio-group>
          </n-form-item>
          <n-form-item label="主机地址"><n-input v-model:value="form.host" placeholder="192.168.1.10 或 server.example.com" class="kf-mono" /></n-form-item>
          <n-form-item label="端口"><n-input-number v-model:value="form.port" :min="1" :max="65535" style="width:140px" /></n-form-item>
          <n-form-item label="用户名"><n-input v-model:value="form.username" /></n-form-item>
          <n-form-item label="登录密码">
            <n-input v-model:value="form.password" type="password" show-password-on="click" autocomplete="off"
              :placeholder="editId ? '留空保持不变' : '加密存入数据库，不回显'" />
          </n-form-item>
          <n-form-item label="默认远端目录"><n-input v-model:value="form.remote_dir" placeholder="/var/www/releases（节点可覆盖）" class="kf-mono" /></n-form-item>
        </n-form>
        <template #footer><div class="kf-flex" style="justify-content:flex-end">
          <n-button size="small" @click="showModal = false">取消</n-button>
          <n-button size="small" type="primary" :loading="saving" @click="save">保存</n-button>
        </div></template>
      </n-card>
    </n-modal>

    <!-- 连接详情 -->
    <n-modal v-model:show="showTest" style="width:600px">
      <n-card :title="`连接详情 · ${testResult?.name || ''}`" :bordered="false" size="small">
        <pre class="kf-log">{{ testResult?.detail }}</pre>
      </n-card>
    </n-modal>

    <!-- 接入探针 -->
    <n-modal v-model:show="showEnroll" style="width:620px">
      <n-card title="接入探针节点（kunai-agent）" :bordered="false" size="small">
        <template v-if="!enrollResult">
          <n-form label-width="100" size="small">
            <n-form-item label="探针名称"><n-input v-model:value="enrollForm.name" placeholder="如：win-pack-01 或 prod-dmz-01" /></n-form-item>
            <n-form-item label="调度标签">
              <n-input v-model:value="enrollForm.labels" placeholder="逗号分隔，如：windows, vs2022, prod" />
            </n-form-item>
          </n-form>
          <div class="kf-muted" style="font-size:12px">生成的一次性接入令牌有效期为 15 分钟，探针首次注册后会自动保存长期 Token 到本地。</div>
        </template>
        <template v-else>
          <n-alert type="success" :title="`令牌已生成（有效期至 ${toLocal(enrollResult.expires_at)}）`" style="margin-bottom:12px">
            一次性 Token：<code class="kf-mono">{{ enrollResult.token }}</code>
            <n-button size="tiny" text type="primary" style="margin-left:8px" @click="copyText(enrollResult.token, '已复制 Token')">复制</n-button>
          </n-alert>
          <div class="kf-flex" style="justify-content:space-between;margin-bottom:8px">
            <n-radio-group v-model:value="enrollOsTab" size="small">
              <n-radio-button value="windows">Windows</n-radio-button>
              <n-radio-button value="linux">Linux</n-radio-button>
              <n-radio-button value="macos">macOS</n-radio-button>
            </n-radio-group>
            <n-checkbox v-model:checked="enrollPluginOnly">仅插件白名单模式（禁 Shell）</n-checkbox>
          </div>
          <pre class="kf-log enroll-cmd">{{ enrollCommand }}</pre>
          <div class="kf-flex" style="justify-content:space-between;margin-top:8px">
            <span class="kf-muted" style="font-size:11.5px">可用 <code>kunai-agent init-plugin my-deploy</code> 一键生成示例插件骨架</span>
            <n-button size="small" type="primary" secondary @click="copyText(enrollCommand, '已复制启动命令')">复制命令</n-button>
          </div>
        </template>
        <template #footer>
          <div class="kf-flex" style="justify-content:flex-end">
            <n-button size="small" @click="showEnroll = false; loadAgents()">{{ enrollResult ? '关闭并刷新列表' : '取消' }}</n-button>
            <n-button v-if="!enrollResult" size="small" type="primary" :loading="enrolling" @click="submitEnroll">生成接入命令</n-button>
          </div>
        </template>
      </n-card>
    </n-modal>

    <!-- 探针详情 -->
    <n-modal v-model:show="showAgentDetail" style="width:680px">
      <n-card :title="`探针详情 · ${detailAgent?.name || ''}`" :bordered="false" size="small">
        <template v-if="detailAgent">
          <div class="detail-grid">
            <div><span class="kf-muted">状态：</span><b>{{ detailAgent.status === 'disabled' ? '已禁用' : detailAgent.online ? '在线' : '离线' }}</b></div>
            <div><span class="kf-muted">系统：</span><span class="kf-mono">{{ osLabel(detailAgent.os) }} / {{ detailAgent.arch || '—' }}</span></div>
            <div><span class="kf-muted">主机名：</span><span class="kf-mono">{{ detailAgent.hostname || '—' }}</span></div>
            <div><span class="kf-muted">IP / 版本：</span><span class="kf-mono">{{ detailAgent.ip || '—' }} / v{{ detailAgent.agent_version || '—' }}</span></div>
            <div><span class="kf-muted">安全模式：</span>{{ detailAgent.security_mode === 'plugin_only' ? '仅插件白名单（plugin_only）' : '完整模式（full）' }}</div>
            <div><span class="kf-muted">可用 Shell：</span><span class="kf-mono">{{ (detailAgent.capabilities?.shells || []).join(', ') || '—' }}</span></div>
          </div>

          <template v-if="detailAgent.metrics && detailAgent.metrics.mem_total_bytes > 0">
            <div class="detail-sec kf-flex" style="justify-content:space-between">
              <span>主机实时指标</span>
              <span class="kf-muted" style="font-weight:400;font-size:11.5px">
                负载(1m) {{ Number(detailAgent.metrics.load_avg_1m || 0).toFixed(2) }} · 运行 {{ fmtUptime(detailAgent.metrics.uptime_secs) }} · {{ toLocal(detailAgent.metrics.sampled_at || detailAgent.last_heartbeat_at) }}
              </span>
            </div>
            <div class="ag-detail-metrics">
              <div class="ag-dm-item">
                <div class="ag-dm-head"><span>CPU</span><b class="kf-num">{{ Number(detailAgent.metrics.cpu_percent || 0).toFixed(1) }}%</b></div>
                <div class="ag-dm-track"><div class="ag-dm-fill" :style="{ width: `${Math.min(100, detailAgent.metrics.cpu_percent || 0)}%`, background: metricColor(Number(detailAgent.metrics.cpu_percent || 0)) }" /></div>
              </div>
              <div class="ag-dm-item">
                <div class="ag-dm-head"><span>内存</span><b class="kf-num">{{ metricPct(detailAgent.metrics.mem_used_bytes, detailAgent.metrics.mem_total_bytes) }}% ({{ fmtBytes(detailAgent.metrics.mem_used_bytes) }} / {{ fmtBytes(detailAgent.metrics.mem_total_bytes) }})</b></div>
                <div class="ag-dm-track"><div class="ag-dm-fill" :style="{ width: `${metricPct(detailAgent.metrics.mem_used_bytes, detailAgent.metrics.mem_total_bytes)}%`, background: metricColor(metricPct(detailAgent.metrics.mem_used_bytes, detailAgent.metrics.mem_total_bytes)) }" /></div>
              </div>
              <div class="ag-dm-item">
                <div class="ag-dm-head"><span>磁盘</span><b class="kf-num">{{ metricPct(detailAgent.metrics.disk_used_bytes, detailAgent.metrics.disk_total_bytes) }}% ({{ fmtBytes(detailAgent.metrics.disk_used_bytes) }} / {{ fmtBytes(detailAgent.metrics.disk_total_bytes) }})</b></div>
                <div class="ag-dm-track"><div class="ag-dm-fill" :style="{ width: `${metricPct(detailAgent.metrics.disk_used_bytes, detailAgent.metrics.disk_total_bytes)}%`, background: metricColor(metricPct(detailAgent.metrics.disk_used_bytes, detailAgent.metrics.disk_total_bytes)) }" /></div>
              </div>
            </div>
          </template>

          <div class="detail-sec kf-flex" style="justify-content:space-between">
            <span>上报工具链（{{ (detailAgent.capabilities?.toolchains || []).length }}）</span>
            <n-button size="tiny" text type="primary" @click="showAgentDetail = false; router.push({ path: '/toolchains', query: { agent: detailAgent.id } })">管理 / 指定自定义路径 →</n-button>
          </div>
          <n-table v-if="(detailAgent.capabilities?.toolchains || []).length" size="small" :bordered="false">
            <thead><tr><th>工具</th><th>版本</th><th>来源</th><th>路径</th></tr></thead>
            <tbody>
              <tr v-for="t in detailAgent.capabilities.toolchains" :key="t.id || (t.tool + t.path)">
                <td><b>{{ t.tool }}</b></td>
                <td class="kf-mono" :title="t.raw || ''">{{ t.version }}</td>
                <td>
                  <n-tag size="tiny" :bordered="false" :type="t.source === 'custom' ? 'warning' : t.default ? 'success' : 'default'">
                    {{ t.source === 'custom' ? '自定义' : t.default ? 'PATH 默认' : '自动检测' }}
                  </n-tag>
                </td>
                <td class="kf-mono kf-muted" style="word-break:break-all" :title="t.raw || ''">{{ t.path }}</td>
              </tr>
            </tbody>
          </n-table>
          <div v-else class="kf-muted" style="font-size:12px">暂无探测到的工具链</div>

          <div class="detail-sec">已加载插件（{{ (detailAgent.capabilities?.plugins || []).length }}）</div>
          <div v-if="(detailAgent.capabilities?.plugins || []).length" class="plugin-list">
            <div v-for="p in detailAgent.capabilities.plugins" :key="p.name" class="plugin-card">
              <div class="kf-flex" style="justify-content:space-between">
                <span><b>{{ p.name }}</b> <span class="kf-muted kf-mono">v{{ p.version || '1.0.0' }}</span></span>
                <span class="kf-muted" style="font-size:11.5px">{{ p.description }}</span>
              </div>
              <div v-for="act in (p.actions || [])" :key="act.id" class="plugin-act">
                <code class="kf-mono">{{ p.name }}:{{ act.id }}</code>
                <span style="margin-left:6px">{{ act.label }}</span>
                <span v-if="act.params?.length" class="kf-muted" style="margin-left:8px;font-size:11px">
                  参数：{{ act.params.map((x: any) => x.key + (x.required ? '*' : '')).join(', ') }}
                </span>
              </div>
            </div>
          </div>
          <div v-else class="kf-muted" style="font-size:12px">暂无本地插件（可在目标机执行 <code>kunai-agent init-plugin demo</code> 创建）</div>
        </template>
      </n-card>
    </n-modal>

    <!-- 编辑探针 -->
    <n-modal v-model:show="showEditAgent" style="width:460px">
      <n-card title="编辑探针" :bordered="false" size="small">
        <n-form label-width="96" size="small">
          <n-form-item label="名称"><n-input v-model:value="editAgentForm.name" /></n-form-item>
          <n-form-item label="调度标签"><n-input v-model:value="editAgentForm.labels" placeholder="逗号分隔，如：windows, vs2022" /></n-form-item>
          <n-form-item label="最大并发"><n-input-number v-model:value="editAgentForm.max_concurrency" :min="1" :max="32" style="width:120px" /></n-form-item>
          <n-form-item label="禁用状态"><n-switch v-model:value="editAgentForm.disabled" /></n-form-item>
        </n-form>
        <template #footer><div class="kf-flex" style="justify-content:flex-end">
          <n-button size="small" @click="showEditAgent = false">取消</n-button>
          <n-button size="small" type="primary" :loading="savingAgent" @click="saveAgent">保存</n-button>
        </div></template>
      </n-card>
    </n-modal>
  </div>
</template>

<style scoped>
.row-ops { display: inline-flex; gap: 10px; align-items: center; }
.ag-status { display: inline-flex; align-items: center; gap: 6px; font-size: 12.5px; }
.ag-labels { display: flex; flex-wrap: wrap; gap: 4px; }
.ag-metrics { display: flex; flex-wrap: wrap; gap: 4px; }
.ag-detail-metrics { display: grid; grid-template-columns: repeat(3, 1fr); gap: 10px; }
.ag-dm-item { background: var(--kf-surface-soft); border: 1px solid var(--kf-border); border-radius: 6px; padding: 8px 10px; }
.ag-dm-head { display: flex; justify-content: space-between; font-size: 11.5px; margin-bottom: 5px; gap: 6px; }
.ag-dm-head b { white-space: nowrap; font-size: 11px; }
.ag-dm-track { height: 6px; border-radius: 999px; background: var(--kf-surface); overflow: hidden; border: 1px solid var(--kf-border); }
.ag-dm-fill { height: 100%; border-radius: 999px; }
.enroll-cmd { white-space: pre-wrap; word-break: break-all; max-height: 180px; }
.detail-grid { display: grid; grid-template-columns: 1fr 1fr; gap: 8px 16px; font-size: 12.5px; margin-bottom: 12px; }
.detail-sec { font-weight: 600; font-size: 12.5px; margin: 14px 0 6px; padding-top: 10px; border-top: 1px solid var(--kf-border); }
.plugin-list { display: flex; flex-direction: column; gap: 8px; }
.plugin-card { border: 1px solid var(--kf-border); border-radius: 6px; padding: 8px 10px; background: var(--kf-surface-soft); }
.plugin-act { margin-top: 5px; font-size: 12px; }
</style>
