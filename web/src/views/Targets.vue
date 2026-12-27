<script setup lang="ts">
import { computed, onMounted, ref } from 'vue'
import { useMessage } from 'naive-ui'
import KfTable from '@/components/KfTable.vue'
import { api, errMsg } from '@/api'
import { session } from '@/store'
import { toLocal } from '@/time'

const message = useMessage()
const loading = ref(false)
const targetsInfo = ref<any>({ mcp_connected: false, remote: [], local_probe: {} })
const creds = ref<any[]>([])
const projects = ref<any[]>([])
const showAdd = ref(false)
const checkResult = ref<string | null>(null)
const showCheck = ref(false)
const newCred = ref({ name: '', project_id: null as string | null, value: '' })

const TOOL_META = [
  { key: 'java', label: 'Java', note: 'JDK 大版本：8 / 11 / 17 / 21' },
  { key: 'node', label: 'Node.js', note: '主版本号，如 22 / 24 / 26' },
  { key: 'maven', label: 'Maven', note: '主.次版本，如 3.9 / 3.8' },
  { key: 'rust', label: 'Rust', note: 'rustc 版本号' },
  { key: 'go', label: 'Go', note: '完整版本号，如 1.26.4' }
]
const installs = ref<any[]>([])
const addingTool = ref('')
const addPath = ref('')
const adding = ref(false)
const installsByTool = computed(() => {
  const m: Record<string, any[]> = {}
  for (const t of TOOL_META) m[t.key] = []
  for (const i of installs.value) (m[i.tool] ||= []).push(i)
  return m
})
function startAdd(tool: string) { addingTool.value = tool; addPath.value = '' }
function cancelAdd() { addingTool.value = ''; addPath.value = '' }
async function submitAdd() {
  if (!addPath.value.trim()) return message.warning('请填写路径')
  adding.value = true
  try {
    const r = await api.post('/toolchain-installs', { tool: addingTool.value, path: addPath.value.trim() })
    message.success(`已添加自定义路径（${r.version}）`)
    cancelAdd()
    load()
  } catch (e) { message.error(errMsg(e)) } finally { adding.value = false }
}
async function delInstall(inst: any) {
  try { await api.del(`/toolchain-installs/${inst.id}`); message.success('已删除自定义路径'); load() }
  catch (e) { message.error(errMsg(e)) }
}

const hostColumns = [
  { title: '目标', key: 'name', width: 220 },
  { title: '地址', key: 'addr', width: 180 },
  { title: '动作（快捷命令）', key: 'acts', width: 340 },
  { title: '操作', key: 'op', width: 130 }
]
const credentialCols = [
  { title: '名称', key: 'name', width: 220 }, { title: '作用域', key: 'scope', width: 160 },
  { title: '值（加密不回显）', key: 'hint', width: 150 }, { title: '更新时间', key: 'updated_at', width: 180 }, { title: '操作', key: 'op', width: 90 }
]

async function load() {
  loading.value = true
  try {
    const [t, c, p] = await Promise.all([api.get('/targets'), api.get('/credentials'), api.get('/projects')])
    targetsInfo.value = t; creds.value = c; projects.value = p
    installs.value = t.local_toolchains || []
  } catch (e) { message.error(errMsg(e)) } finally { loading.value = false }
}
async function saveCred() {
  if (!newCred.value.name || !newCred.value.value) return message.warning('请填写名称与密文')
  try {
    await api.post('/credentials', newCred.value)
    showAdd.value = false
    newCred.value = { name: '', project_id: null, value: '' }
    message.success('凭据已 AES-256-GCM 加密保存（不可回读）')
    load()
  } catch (e) { message.error(errMsg(e)) }
}
async function delCred(id: string) {
  try { await api.del(`/credentials/${id}`); load() } catch (e) { message.error(errMsg(e)) }
}
async function doCheck(row: any) {
  try {
    const r = await api.post('/targets/check', { server: row.host })
    checkResult.value = JSON.stringify(r, null, 2)
    showCheck.value = true
  } catch (e) { message.error(errMsg(e)) }
}
const mcpFriendlyError = computed(() => {
  const e = String(targetsInfo.value.mcp_error || '')
  if (!e) return ''
  if (e.includes('No such file') || e.includes('启动失败') || e.includes('Cannot find')) {
    return 'KunTerminal MCP 通道尚未配置：请在启动 KunAIFlow 时设置环境变量 KUNTERMINAL_MCP_BIN 指向 KunTerminal 可执行文件，并重启服务；然后在 KunTerminal「系统设置 → MCP 服务」开启本机接入并共享连接。'
  }
  if (e.includes('timeout') || e.includes('超时')) return '连接 KunTerminal MCP 超时：请确认 KunTerminal 正在运行并已开启 MCP 服务。'
  if (e.includes('未找到') || e.includes('NOT_AVAILABLE')) return '未找到匹配主机：请在 KunTerminal 中共享相应 SSH 连接。'
  return e
})
onMounted(load)
</script>

<template>
  <div class="kf-page">
    <div class="kf-head">
      <div><h1 class="kf-title">目标机与环境</h1><div class="kf-sub">真实工具链探测 · KunTerminal MCP 连接状态 · 加密凭据库</div></div>
      <n-button size="small" :loading="loading" @click="load">刷新探测</n-button>
    </div>

    <n-card size="small" style="margin-bottom:14px">
      <template #header><div class="kf-flex"><b>本机工具链（多版本）</b><n-tag size="tiny" :bordered="false" type="info">自动检测 + 自定义路径</n-tag></div></template>
      <template #header-extra><n-button size="tiny" text type="primary" @click="load">重新探测</n-button></template>
      <div class="tc-grid">
        <div v-for="t in TOOL_META" :key="t.key" class="tc-row">
          <div class="tc-label">
            <b>{{ t.label }}</b>
            <span class="kf-muted">{{ t.note }}</span>
          </div>
          <div class="tc-list">
            <div v-for="inst in installsByTool[t.key]" :key="inst.id || inst.path" class="tc-item">
              <n-tag size="small" :bordered="false" :type="inst.default ? 'success' : 'info'">{{ inst.version }}</n-tag>
              <span class="kf-mono tc-path" :title="inst.path">{{ inst.path }}</span>
              <n-tag size="tiny" :bordered="false" :type="inst.source === 'custom' ? 'warning' : 'default'">{{ inst.source === 'custom' ? '自定义' : inst.default ? 'PATH 默认' : '自动检测' }}</n-tag>
              <n-button v-if="inst.source === 'custom'" size="tiny" text type="error" @click="delInstall(inst)">删除</n-button>
            </div>
            <div v-if="!installsByTool[t.key].length" class="kf-muted" style="font-size:12px">未检测到可用版本，可添加自定义路径</div>
            <div v-if="addingTool === t.key" class="tc-add-form">
              <n-input v-model:value="addPath" size="small" class="kf-mono" placeholder="可执行文件或安装目录，如 /Library/Java/JavaVirtualMachines/zulu-8.jdk/Contents/Home" @keydown.enter="submitAdd" />
              <n-button size="small" type="primary" :loading="adding" @click="submitAdd">添加</n-button>
              <n-button size="small" @click="cancelAdd">取消</n-button>
            </div>
          </div>
          <div>
            <n-button size="tiny" :disabled="addingTool === t.key" @click="startAdd(t.key)">+ 自定义路径</n-button>
          </div>
        </div>
      </div>
      <div class="kf-muted" style="margin-top:8px">自动检测扫描 PATH 与常见安装目录（JavaVirtualMachines / sdkman / nvm / rustup 等）；自定义路径只做探测登记，不改动安装。构建 preflight 会按流水线声明的版本自动选用匹配的安装路径。</div>
    </n-card>

    <n-card size="small" title="KunTerminal MCP 连接状态" style="margin-bottom:14px">
      <div v-if="targetsInfo.mcp_connected" class="kf-flex">
        <n-tag type="success" :bordered="false">MCP 已连接</n-tag><span>已授权主机 {{ targetsInfo.remote.length }} 台</span>
      </div>
      <template v-else>
        <n-tag type="warning" :bordered="false">MCP 未连接 / 未配置</n-tag>
        <p class="kf-muted">{{ mcpFriendlyError }}</p>
        <details style="margin-top:6px">
          <summary class="kf-muted" style="cursor:pointer;font-size:12px">技术详情</summary>
          <pre class="kf-log" style="max-height:120px;margin-top:6px">{{ targetsInfo.mcp_error }}</pre>
        </details>
      </template>
    </n-card>

    <n-card size="small" title="KunTerminal 已授权主机（MCP 实时列表）" style="margin-bottom:14px">
      <KfTable :columns="hostColumns" :data="targetsInfo.remote.map((r: any) => ({ ...r, addr: `${r.host}:${r.port}`, acts: r.actions.map((a: any) => a.name).join(', ') }))" empty="暂无已授权主机：请在 KunTerminal「系统设置 → MCP 服务」开启本机接入并勾选要共享的连接">
        <template #cell-op="{ row }"><n-button size="tiny" text type="primary" @click="doCheck(row)">健康探测</n-button></template>
      </KfTable>
    </n-card>

    <n-card size="small">
      <template #header><div class="kf-flex"><b>凭据库（AES-256-GCM 加密，只写不回显）</b></div></template>
      <template #header-extra>
        <n-button v-if="session.role === 'admin'" size="small" type="primary" @click="showAdd = true">新增凭据</n-button>
      </template>
      <KfTable :columns="credentialCols" :data="creds.map((c: any) => ({ ...c, updated_at: toLocal(c.updated_at) }))" empty="还没有凭据，点击右上角「新增凭据」添加">
        <template #cell-op="{ row }">
          <n-button v-if="session.role === 'admin'" size="tiny" text type="error" @click="delCred(row.id)">删除</n-button>
        </template>
      </KfTable>
      <div class="kf-muted" style="margin-top:10px">流水线环境变量中使用 cred:&lt;凭据ID&gt; 引用密文，执行时注入进程环境并在日志中自动脱敏为 ***。</div>
    </n-card>

    <n-modal v-model:show="showAdd" style="width:440px">
      <n-card title="新增凭据" :bordered="false" size="small">
        <n-form label-width="90" size="small">
          <n-form-item label="名称"><n-input v-model:value="newCred.name" placeholder="GIT_TOKEN" /></n-form-item>
          <n-form-item label="所属项目"><n-select v-model:value="newCred.project_id" :options="projects.map(p => ({ label: p.name, value: p.id }))" clearable placeholder="全团队通用" /></n-form-item>
          <n-form-item label="密文值"><n-input v-model:value="newCred.value" type="password" show-password-on="click" /></n-form-item>
        </n-form>
        <template #footer><div class="kf-flex" style="justify-content:flex-end">
          <n-button size="small" @click="showAdd = false">取消</n-button><n-button size="small" type="primary" @click="saveCred">加密保存</n-button>
        </div></template>
      </n-card>
    </n-modal>

    <n-modal v-model:show="showCheck" style="width:600px">
      <n-card title="check_server 实时结果" :bordered="false" size="small">
        <pre class="kf-log">{{ checkResult }}</pre>
      </n-card>
    </n-modal>
  </div>
</template>

<style scoped>
.tc-grid { display: flex; flex-direction: column; }
.tc-row { display: grid; grid-template-columns: 150px 1fr auto; gap: 10px; align-items: flex-start; padding: 9px 0; border-bottom: 1px dashed #eef2f7; }
.tc-row:last-child { border-bottom: none; }
.tc-label { display: flex; flex-direction: column; gap: 2px; }
.tc-label .kf-muted { font-size: 11px; }
.tc-list { display: flex; flex-direction: column; gap: 5px; min-width: 0; }
.tc-item { display: flex; align-items: center; gap: 8px; min-width: 0; }
.tc-path { font-size: 11px; color: #64748b; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; flex: 1; min-width: 0; }
.tc-add-form { display: flex; gap: 6px; align-items: center; }
</style>
