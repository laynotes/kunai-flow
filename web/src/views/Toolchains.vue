<script setup lang="ts">
import { computed, onMounted, reactive, ref, watch } from 'vue'
import { useRoute, useRouter } from 'vue-router'
import { useDialog, useMessage } from 'naive-ui'
import { api, errMsg } from '@/api'
import { confirmDialog } from '@/confirm'
import { session } from '@/store'
import { toLocal } from '@/time'
import { stackPresets, type PluginSpec, type StackSpec } from '@/toolchains'

const route = useRoute()
const router = useRouter()
const message = useMessage()
const dialog = useDialog()
const activeTab = ref('java')
const loading = ref(false)
const metaLoaded = ref(false)
const installs = ref<any[]>([])
const customTypes = ref<any[]>([])
const creds = ref<any[]>([])
const projects = ref<any[]>([])
const addingTool = ref('')
const addPath = ref('')
const adding = ref(false)
const localServerOs = ref('linux')
const localProbeLoading = ref(false)
const localLoaded = ref(false)

const TOOL_META = [
  { key: 'java', label: 'Java', note: 'JDK 大版本：8 / 11 / 17 / 21' },
  { key: 'node', label: 'Node.js', note: '主版本号，如 22 / 24 / 26' },
  { key: 'maven', label: 'Maven', note: '主.次版本，如 3.9 / 3.8' },
  { key: 'rust', label: 'Rust', note: 'rustc 版本号' },
  { key: 'go', label: 'Go', note: '完整版本号，如 1.26.4' }
]
const installsByTool = computed(() => {
  const m: Record<string, any[]> = {}
  for (const t of TOOL_META) m[t.key] = []
  for (const ct of customTypes.value) m[ct.key] = []
  for (const i of installs.value) (m[i.tool] ||= []).push(i)
  return m
})

const servers = ref<any[]>([])
const agents = ref<any[]>([])
const serverInstalls = ref<Record<string, any[]>>({})
const serverProbeLoading = ref<Record<string, boolean>>({})
const serverProbeError = ref<Record<string, string>>({})
const agentInstalls = ref<Record<string, any[]>>({})
const agentProbeLoading = ref<Record<string, boolean>>({})
const agentProbeError = ref<Record<string, string>>({})
const sshServers = computed(() => servers.value.filter((s: any) => s.protocol === 'ssh' || s.protocol === 'sftp'))
const selectedTarget = ref('local')
const selectedServer = computed(() => sshServers.value.find((s: any) => s.id === selectedTarget.value) || null)
const selectedAgent = computed(() => agents.value.find((a: any) => a.id === selectedTarget.value) || null)
const currentInstalls = computed(() => {
  if (selectedTarget.value === 'local') return installs.value
  if (selectedAgent.value) return agentInstalls.value[selectedTarget.value] || []
  return serverInstalls.value[selectedTarget.value] || []
})
const targetLabel = computed(() => {
  if (selectedTarget.value === 'local') return '本机'
  if (selectedAgent.value) return selectedAgent.value.name || '探针'
  return selectedServer.value?.name || '服务器'
})
function installsForCurrent(tool: string) { return currentInstalls.value.filter((i: any) => i.tool === tool) }
watch([selectedTarget, currentInstalls], () => {
  for (const st of Object.values(stackPresets)) {
    for (const pl of st.plugins) {
      const list = installsForCurrent(pl.probeKey)
      if (!list.length) continue
      const cur = selected[st.key][pl.key]
      if (list.some((i: any) => versionMatches(pl.key, cur, i.version))) continue
      const hit = list.find((i: any) => pl.options.includes(i.version))
      if (hit) selected[st.key][pl.key] = hit.version
    }
  }
})

const allToolMeta = computed(() => [...TOOL_META, ...customTypes.value.map((ct: any) => ({ key: ct.key, label: ct.label, note: ct.key }))])
function installsOf(srvId: string, tool: string) { return (serverInstalls.value[srvId] || []).filter((i: any) => i.tool === tool) }
function installsOfAgent(agId: string, tool: string) { return (agentInstalls.value[agId] || []).filter((i: any) => i.tool === tool) }
function agentOsShort(os: string) { return os === 'darwin' ? 'MAC' : os === 'windows' ? 'WIN' : os === 'linux' ? 'LIN' : (os || 'AGT').slice(0, 3).toUpperCase() }
async function probeServer(srv: any) {
  serverProbeLoading.value = { ...serverProbeLoading.value, [srv.id]: true }
  serverProbeError.value = { ...serverProbeError.value, [srv.id]: '' }
  try {
    const r = await api.get(`/servers/${srv.id}/toolchains`)
    serverInstalls.value = { ...serverInstalls.value, [srv.id]: r.installs || [] }
  } catch (e) { serverProbeError.value = { ...serverProbeError.value, [srv.id]: errMsg(e) } }
  finally { serverProbeLoading.value = { ...serverProbeLoading.value, [srv.id]: false } }
}
async function probeAgent(ag: any) {
  agentProbeLoading.value = { ...agentProbeLoading.value, [ag.id]: true }
  agentProbeError.value = { ...agentProbeError.value, [ag.id]: '' }
  try {
    const r = await api.get(`/agents/${ag.id}/toolchains`)
    agentInstalls.value = { ...agentInstalls.value, [ag.id]: r.installs || [] }
  } catch (e) { agentProbeError.value = { ...agentProbeError.value, [ag.id]: errMsg(e) } }
  finally { agentProbeLoading.value = { ...agentProbeLoading.value, [ag.id]: false } }
}
// 只在点击对应服务器或探针时才探测（不再进入页面时批量探测全部服务器）
function selectServer(srv: any) {
  selectedTarget.value = srv.id
  addingTool.value = ''
  if (!serverInstalls.value[srv.id] && !serverProbeLoading.value[srv.id]) probeServer(srv)
}
function selectAgent(ag: any) {
  selectedTarget.value = ag.id
  addingTool.value = ''
  if (!agentInstalls.value[ag.id] && !agentProbeLoading.value[ag.id]) probeAgent(ag)
}
function selectLocal() {
  selectedTarget.value = 'local'
  addingTool.value = ''
}

const selected = reactive<Record<string, Record<string, string>>>({})
for (const s of Object.values(stackPresets)) {
  selected[s.key] = {}
  for (const p of s.plugins) selected[s.key][p.key] = p.defaultValue
}
const stacks = computed(() => Object.values(stackPresets))

const currentTargetLoading = computed(() => {
  if (selectedTarget.value === 'local') return localProbeLoading.value
  if (selectedAgent.value) return !!agentProbeLoading.value[selectedAgent.value.id]
  if (selectedServer.value) return !!serverProbeLoading.value[selectedServer.value.id]
  return loading.value
})

async function probeLocal(force = false) {
  localProbeLoading.value = true
  try {
    const t = await api.get(force ? '/targets?refresh=1' : '/targets')
    installs.value = t.local_toolchains || []
    localLoaded.value = true
    if (t.server_os) localServerOs.value = String(t.server_os).toLowerCase()
    if (!autoSelected) { autoSelected = true; autoPickDefaults() }
  } catch (e) { message.error(errMsg(e)) }
  finally { localProbeLoading.value = false }
}

let autoSelected = false
async function load() {
  loading.value = true
  try {
    // Fast metadata loads immediately so SSH servers appear without waiting on slow /targets probe
    const [ct, c, p, sv, ag] = await Promise.all([
      api.get('/toolchain-types').catch(() => []),
      api.get('/credentials').catch(() => []),
      api.get('/projects').catch(() => []),
      api.get('/servers').catch(() => []),
      api.get('/agents').catch(() => [])
    ])
    customTypes.value = ct || []
    creds.value = c || []; projects.value = p || []; servers.value = sv || []; agents.value = ag || []
    metaLoaded.value = true
    const qAgent = String(route.query.agent || '')
    if (qAgent && agents.value.some((a: any) => a.id === qAgent) && !autoSelected) {
      selectedTarget.value = qAgent
    } else if (
      selectedTarget.value !== 'local' &&
      !sshServers.value.some((s: any) => s.id === selectedTarget.value) &&
      !agents.value.some((a: any) => a.id === selectedTarget.value)
    ) {
      selectedTarget.value = 'local'
    }
    if (selectedServer.value) probeServer(selectedServer.value)
    else if (selectedAgent.value) probeAgent(selectedAgent.value)

    await probeLocal(false)
  } catch (e) { message.error(errMsg(e)) } finally { loading.value = false }
}
async function refreshProbe() {
  if (selectedTarget.value === 'local') await probeLocal(true)
  else if (selectedAgent.value) await probeAgent(selectedAgent.value)
  else if (selectedServer.value) await probeServer(selectedServer.value)
}
function autoPickDefaults() {
  for (const s of Object.values(stackPresets)) {
    for (const pl of s.plugins) {
      const hit = installs.value.find((i: any) => i.tool === pl.probeKey && pl.options.includes(i.version))
      if (hit) selected[s.key][pl.key] = hit.version
    }
  }
}
function versionMatches(key: string, want: string, got: string): boolean {
  if (key === 'jdk' || key === 'node') return got === want
  if (key === 'maven') return got === want || (want === '3.9' && got === '3.8')
  if (key === 'rust') return want === 'stable' || got === want || got.startsWith(`${want}.`)
  return got === want || got.startsWith(`${want}.`)
}
function matchState(p: PluginSpec, stackKey: string) {
  const want = selected[stackKey]?.[p.key] ?? ''
  if (!want) return { type: 'info' as const, label: '未启用此插件', detail: '流水线 preflight 将跳过该插件' }
  const list = installsForCurrent(p.probeKey)
  const who = targetLabel.value
  if (!list.length) return { type: 'warning' as const, label: `${who}未检测到`, detail: `${who}没有该插件的可用安装，可添加自定义路径` }
  const hit = list.find((i: any) => versionMatches(p.key, want, i.version))
  if (hit) return { type: 'success' as const, label: `${who}匹配 · ${hit.version}`, detail: hit.path }
  return { type: 'warning' as const, label: `${who}未匹配 · 已装 ${list.map((i: any) => i.version).join(' / ')}`, detail: `${who}版本与所选不一致；可在上方工具链中添加对应版本的目录` }
}

function startAdd(tool: string) { addingTool.value = tool; addPath.value = '' }
function cancelAdd() { addingTool.value = ''; addPath.value = '' }
function customPathPlaceholder(tool: string): string {
  const os = selectedTarget.value === 'local'
    ? localServerOs.value
    : selectedAgent.value
      ? String(selectedAgent.value.os || 'linux').toLowerCase()
      : 'linux'
  if (os === 'windows') {
    if (tool === 'java') return '如 C:\\Program Files\\Eclipse Adoptium\\jdk-21'
    if (tool === 'maven') return '如 C:\\apache-maven-3.9.9\\bin\\mvn.cmd'
    if (tool === 'node') return '如 C:\\Program Files\\nodejs\\node.exe'
    if (tool === 'go') return '如 C:\\Program Files\\Go\\bin\\go.exe'
    if (tool === 'rust') return '如 C:\\Users\\Administrator\\.cargo\\bin\\rustc.exe'
    return '可执行文件或安装目录，如 C:\\tools\\bin'
  }
  if (os === 'darwin') {
    if (tool === 'java') return '如 /Library/Java/JavaVirtualMachines/zulu-21.jdk/Contents/Home'
    if (tool === 'maven') return '如 /opt/homebrew/opt/maven/bin/mvn'
    return '可执行文件或安装目录，如 /opt/homebrew/bin'
  }
  if (tool === 'java') return '如 /home/user/opt/jdk21/bin/java'
  if (tool === 'maven') return '如 /home/user/opt/maven/bin/mvn'
  if (tool === 'node') return '如 /opt/node22/bin/node'
  if (tool === 'go') return '如 /usr/local/go/bin/go'
  if (tool === 'rust') return '如 /home/user/.cargo/bin/rustc'
  return '可执行文件或安装目录，如 /opt/tool/bin'
}
async function submitAdd() {
  if (!addPath.value.trim()) return message.warning('请填写路径')
  adding.value = true
  try {
    const payload: any = { tool: addingTool.value, path: addPath.value.trim() }
    if (selectedTarget.value !== 'local') payload.server_id = selectedTarget.value
    const r = await api.post('/toolchain-installs', payload)
    message.success(`已添加自定义路径（${r.version}）`)
    cancelAdd()
    if (selectedTarget.value === 'local') probeLocal(true)
    else if (selectedAgent.value) probeAgent(selectedAgent.value)
    else if (selectedServer.value) probeServer(selectedServer.value)
  } catch (e) { message.error(errMsg(e)) } finally { adding.value = false }
}
async function delInstall(inst: any) {
  try {
    await api.del(`/toolchain-installs/${inst.id}`)
    message.success('已删除自定义路径')
    if (selectedTarget.value === 'local') probeLocal(true)
    else if (selectedAgent.value) probeAgent(selectedAgent.value)
    else if (selectedServer.value) probeServer(selectedServer.value)
  } catch (e) { message.error(errMsg(e)) }
}

const showAddType = ref(false)
const savingType = ref(false)
const newType = ref({ key: '', label: '', bin: '', version_args: '--version' })
function openAddType() {
  newType.value = { key: '', label: '', bin: '', version_args: '--version' }
  showAddType.value = true
}
async function saveType() {
  if (!newType.value.key.trim() || !newType.value.label.trim() || !newType.value.bin.trim()) return message.warning('请填写插件标识、名称和可执行文件名')
  savingType.value = true
  try {
    await api.post('/toolchain-types', newType.value)
    message.success('自定义插件类型已添加')
    showAddType.value = false
    serverInstalls.value = {}
    agentInstalls.value = {}
    await load()
    await probeLocal(true)
  } catch (e) { message.error(errMsg(e)) } finally { savingType.value = false }
}
async function delType(t: any) {
  if (!await confirmDialog(dialog, { title: '删除自定义插件', content: `确认删除自定义插件「${t.label}（${t.key}）」？它的自定义路径也会一起删除。`, positiveText: '确认删除', negativeText: '取消' })) return
  try {
    await api.del(`/toolchain-types/${t.id}`)
    message.success('已删除')
    serverInstalls.value = {}
    agentInstalls.value = {}
    await load()
    await probeLocal(true)
  }
  catch (e) { message.error(errMsg(e)) }
}

const showAddCred = ref(false)
const newCred = ref({ name: '', project_id: null as string | null, value: '' })
const credentialCols = [
  { title: '名称', key: 'name', width: 220 }, { title: '作用域', key: 'scope', width: 160 },
  { title: '值（加密不回显）', key: 'hint', width: 150 }, { title: '更新时间', key: 'updated_at', width: 180 }, { title: '操作', key: 'op', width: 90 }
]
async function saveCred() {
  if (!newCred.value.name || !newCred.value.value) return message.warning('请填写名称与密文')
  try {
    await api.post('/credentials', newCred.value)
    showAddCred.value = false
    newCred.value = { name: '', project_id: null, value: '' }
    message.success('凭据已 AES-256-GCM 加密保存（不可回读）')
    load()
  } catch (e) { message.error(errMsg(e)) }
}
async function delCred(id: string) {
  try { await api.del(`/credentials/${id}`); load() } catch (e) { message.error(errMsg(e)) }
}

function createWithStack(stack: StackSpec) {
  const q: Record<string, string> = { new: '1', lang: stack.key }
  for (const [k, v] of Object.entries(selected[stack.key])) if (v) q[k] = v
  router.push({ path: '/pipelines', query: q })
}

onMounted(load)
</script>

<template>
  <div class="kf-page">
    <div class="kf-head">
      <div><h1 class="kf-title">环境插件</h1></div>
      <div class="kf-flex">
        <n-button size="small" :loading="currentTargetLoading" @click="refreshProbe">刷新探测</n-button>
        <n-button size="small" type="primary" @click="createWithStack(stackPresets[activeTab])">按当前环境新建流水线</n-button>
      </div>
    </div>

    <div class="env-layout" style="margin-bottom:14px">
      <aside class="env-side">
        <div class="env-side-hd"><b>工具链目录</b><span class="kf-muted" style="font-size:11px">本机 + 服务器</span></div>
        <div class="env-side-list">
          <div class="env-item" :class="{ active: selectedTarget === 'local' }" @click="selectLocal">
            <span class="dot ok"></span>
            <span class="env-name">本机</span>
            <span class="mini kf-num">{{ !localLoaded && localProbeLoading ? '探测中…' : `${installs.length} 个版本` }}</span>
          </div>
          <div class="env-group">服务器</div>
          <div v-for="srv in sshServers" :key="srv.id" class="env-item" :class="{ active: selectedTarget === srv.id }" @click="selectServer(srv)">
            <span class="dot" :class="serverProbeError[srv.id] ? 'bad' : serverInstalls[srv.id] ? 'ok' : 'wait'"></span>
            <span class="env-name">{{ srv.name }}</span>
            <span class="mini">{{ srv.protocol === 'ftp' ? 'FTP' : 'SSH' }}</span>
          </div>
          <div v-if="!metaLoaded" class="kf-muted" style="padding:8px 10px;font-size:12px">加载中…</div>
          <div v-else-if="!sshServers.length" class="kf-muted" style="padding:8px 10px;font-size:12px">还没有 SSH 服务器</div>
          <div class="env-group">探针节点</div>
          <div v-for="ag in agents" :key="ag.id" class="env-item" :class="{ active: selectedTarget === ag.id }" @click="selectAgent(ag)">
            <span class="dot" :class="agentProbeError[ag.id] ? 'bad' : ag.online ? 'ok' : 'wait'"></span>
            <span class="env-name">{{ ag.name }}</span>
            <span class="mini">{{ agentOsShort(ag.os) }}</span>
          </div>
          <div v-if="metaLoaded && !agents.length" class="kf-muted" style="padding:8px 10px;font-size:12px">还没有探针节点</div>
        </div>
      </aside>
      <section class="env-detail">
        <n-card v-if="selectedTarget === 'local'" size="small" style="margin-bottom:14px">
          <template #header><div class="kf-flex"><b>本机工具链（多版本）</b><n-tag size="tiny" :bordered="false" type="info">自动检测 + 自定义路径</n-tag></div></template>
          <template #header-extra><n-button size="tiny" text type="primary" :loading="localProbeLoading" @click="probeLocal(true)">重新探测</n-button></template>
          <div v-if="localProbeLoading && !localLoaded" class="kf-muted">探测中…</div>
          <div v-else class="tc-grid">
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
                <div v-if="addingTool === t.key" class="tc-add-form" style="flex-direction:column;align-items:stretch;gap:4px">
                  <div class="kf-flex" style="gap:6px">
                    <n-input v-model:value="addPath" size="small" class="kf-mono" :placeholder="customPathPlaceholder(t.key)" @keydown.enter="submitAdd" />
                    <n-button size="small" type="primary" :loading="adding" @click="submitAdd">{{ adding ? '探测验证中…' : '添加' }}</n-button>
                    <n-button size="small" @click="cancelAdd">取消</n-button>
                  </div>
                  <span v-if="t.key === 'maven' && !installsByTool['java']?.length" class="kf-muted" style="font-size:11px">提示：Maven 版本探测依赖 Java，建议先确认或添加 JDK 路径。</span>
                </div>
              </div>
              <div>
                <n-button size="tiny" :disabled="addingTool === t.key" @click="startAdd(t.key)">+ 自定义路径</n-button>
              </div>
            </div>
          </div>
          <div class="kf-muted" style="margin-top:8px">自动检测扫描 PATH 与常见安装目录；自定义路径只做探测登记，不改动安装。构建 preflight 会按流水线声明的版本自动选用匹配的安装路径。</div>
        </n-card>
        <n-card v-else-if="selectedServer" size="small" style="margin-bottom:14px">
          <template #header><div class="kf-flex"><b>{{ selectedServer.name }}</b><span class="kf-muted kf-mono">{{ selectedServer.host }}:{{ selectedServer.port }}</span></div></template>
          <template #header-extra><n-button size="tiny" text type="primary" :loading="serverProbeLoading[selectedServer.id]" @click="probeServer(selectedServer)">重新探测</n-button></template>
          <div v-if="serverProbeLoading[selectedServer.id] && !serverInstalls[selectedServer.id]" class="kf-muted">探测中…</div>
          <div v-else-if="serverProbeError[selectedServer.id]" class="kf-muted" style="color:var(--kf-danger-ink)">{{ serverProbeError[selectedServer.id] }}</div>
          <div v-else class="tc-grid">
            <div v-for="t in allToolMeta" :key="t.key" class="tc-row">
              <div class="tc-label"><b>{{ t.label }}</b><span class="kf-muted">{{ t.key }}</span></div>
              <div class="tc-list">
                <div v-for="inst in installsOf(selectedServer.id, t.key)" :key="inst.id || inst.path + inst.version" class="tc-item">
                  <n-tag size="small" :bordered="false" :type="inst.source === 'custom' ? 'warning' : 'info'">{{ inst.version }}</n-tag>
                  <span class="kf-mono tc-path" :title="inst.path">{{ inst.path }}</span>
                  <n-tag size="tiny" :bordered="false" :type="inst.source === 'custom' ? 'warning' : 'default'">{{ inst.source === 'custom' ? '自定义' : '自动检测' }}</n-tag>
                  <n-button v-if="inst.source === 'custom'" size="tiny" text type="error" @click="delInstall(inst)">删除</n-button>
                </div>
                <div v-if="!installsOf(selectedServer.id, t.key).length" class="kf-muted" style="font-size:12px">未检测到，可添加服务器上的自定义路径</div>
                <div v-if="addingTool === t.key" class="tc-add-form" style="flex-direction:column;align-items:stretch;gap:4px">
                  <div class="kf-flex" style="gap:6px">
                    <n-input v-model:value="addPath" size="small" class="kf-mono" :placeholder="customPathPlaceholder(t.key)" @keydown.enter="submitAdd" />
                    <n-button size="small" type="primary" :loading="adding" @click="submitAdd">{{ adding ? '探测验证中…' : '添加' }}</n-button>
                    <n-button size="small" @click="cancelAdd">取消</n-button>
                  </div>
                  <span v-if="t.key === 'maven' && !installsOf(selectedServer.id, 'java').length" class="kf-muted" style="font-size:11px">提示：Maven 版本探测依赖 Java，建议先确认或添加 JDK 路径。</span>
                </div>
              </div>
              <div>
                <n-button size="tiny" :disabled="addingTool === t.key" @click="startAdd(t.key)">+ 自定义路径</n-button>
              </div>
            </div>
          </div>
          <div class="kf-muted" style="margin-top:8px">自动检测扫描 PATH 与常见安装目录；自定义路径只做探测登记，不改动安装。构建 preflight 会按流水线声明的版本自动选用匹配的安装路径。</div>
        </n-card>
        <n-card v-else-if="selectedAgent" size="small" style="margin-bottom:14px">
          <template #header>
            <div class="kf-flex">
              <b>{{ selectedAgent.name }}</b>
              <n-tag size="tiny" :bordered="false" :type="selectedAgent.online ? 'success' : 'warning'">{{ selectedAgent.online ? '在线' : '离线（展示缓存）' }}</n-tag>
              <span class="kf-muted kf-mono">{{ selectedAgent.os || '?' }} / {{ selectedAgent.arch || '?' }}</span>
            </div>
          </template>
          <template #header-extra><n-button size="tiny" text type="primary" :loading="agentProbeLoading[selectedAgent.id]" @click="probeAgent(selectedAgent)">重新探测</n-button></template>
          <div v-if="agentProbeLoading[selectedAgent.id] && !agentInstalls[selectedAgent.id]" class="kf-muted">探测中…</div>
          <div v-else-if="agentProbeError[selectedAgent.id]" class="kf-muted" style="color:var(--kf-danger-ink)">{{ agentProbeError[selectedAgent.id] }}</div>
          <div v-else class="tc-grid">
            <div v-for="t in allToolMeta" :key="t.key" class="tc-row">
              <div class="tc-label"><b>{{ t.label }}</b><span class="kf-muted">{{ t.note || t.key }}</span></div>
              <div class="tc-list">
                <div v-for="inst in installsOfAgent(selectedAgent.id, t.key)" :key="inst.id || inst.path + inst.version" class="tc-item">
                  <n-tag size="small" :bordered="false" :type="inst.version === '?' ? 'error' : inst.source === 'custom' ? 'warning' : inst.default ? 'success' : 'info'">{{ inst.version }}</n-tag>
                  <span class="kf-mono tc-path" :title="inst.raw ? `${inst.path}\n${inst.raw}` : inst.path">{{ inst.path }}</span>
                  <n-tag size="tiny" :bordered="false" :type="inst.source === 'custom' ? 'warning' : 'default'">{{ inst.source === 'custom' ? '自定义' : inst.default ? 'PATH 默认' : '自动检测' }}</n-tag>
                  <n-button v-if="inst.source === 'custom' && inst.id" size="tiny" text type="error" @click="delInstall(inst)">删除</n-button>
                </div>
                <div v-if="!installsOfAgent(selectedAgent.id, t.key).length" class="kf-muted" style="font-size:12px">未检测到，可添加探针机器上的自定义路径</div>
                <div v-if="addingTool === t.key" class="tc-add-form" style="flex-direction:column;align-items:stretch;gap:4px">
                  <div class="kf-flex" style="gap:6px">
                    <n-input v-model:value="addPath" size="small" class="kf-mono" :placeholder="customPathPlaceholder(t.key)" @keydown.enter="submitAdd" />
                    <n-button size="small" type="primary" :loading="adding" @click="submitAdd">{{ adding ? '探测验证中…' : '添加' }}</n-button>
                    <n-button size="small" @click="cancelAdd">取消</n-button>
                  </div>
                  <span v-if="t.key === 'maven' && !installsOfAgent(selectedAgent.id, 'java').length" class="kf-muted" style="font-size:11px">提示：Maven 版本探测依赖 Java，建议先确认或添加 JDK 路径。</span>
                </div>
              </div>
              <div>
                <n-button size="tiny" :disabled="addingTool === t.key || !selectedAgent.online" :title="selectedAgent.online ? '' : '探针离线时无法校验路径'" @click="startAdd(t.key)">+ 自定义路径</n-button>
              </div>
            </div>
          </div>
          <div class="kf-muted" style="margin-top:8px">探针会自动扫描常见安装目录（JDK / Node / Maven / Rust / Go 等）；自定义路径会即时通知在线探针探测验证。在工作流「当前分支 → 工具链版本」即可按分支指定不同版本。</div>
        </n-card>
        <n-empty v-else description="从左侧选择本机、服务器或探针节点" style="margin:40px 0" />
        <n-card size="small" style="margin-bottom:14px">
      <template #header><div class="kf-flex"><b>自定义插件类型</b><n-tag size="tiny" :bordered="false" type="info">任意命令行工具</n-tag></div></template>
      <template #header-extra><n-button size="tiny" type="primary" @click="openAddType">+ 新增插件类型</n-button></template>
      <div v-if="!customTypes.length" class="kf-muted">还没有自定义插件类型。新增后可在工作流「工具链版本」中按版本要求校验（如 python、pnpm、gradle）。</div>
      <div v-for="ct in customTypes" :key="ct.id" class="tc-row">
        <div class="tc-label">
          <b>{{ ct.label }}</b>
          <span class="kf-muted">{{ ct.key }} · {{ ct.bin }} {{ ct.version_args }}</span>
        </div>
        <div class="tc-list">
          <div v-for="inst in installsForCurrent(ct.key)" :key="inst.id || inst.path" class="tc-item">
            <n-tag size="small" :bordered="false" :type="inst.default ? 'success' : 'info'">{{ inst.version }}</n-tag>
            <span class="kf-mono tc-path" :title="inst.path">{{ inst.path }}</span>
            <n-tag size="tiny" :bordered="false" :type="inst.source === 'custom' ? 'warning' : 'default'">{{ inst.source === 'custom' ? '自定义' : inst.default ? 'PATH 默认' : '自动检测' }}</n-tag>
            <n-button v-if="inst.source === 'custom'" size="tiny" text type="error" @click="delInstall(inst)">删除</n-button>
          </div>
          <div v-if="!installsForCurrent(ct.key).length" class="kf-muted" style="font-size:12px">{{ targetLabel }}未检测到可用版本，可添加自定义路径</div>
          <div v-if="addingTool === ct.key" class="tc-add-form">
            <n-input v-model:value="addPath" size="small" class="kf-mono" :placeholder="customPathPlaceholder(ct.key)" @keydown.enter="submitAdd" />
            <n-button size="small" type="primary" :loading="adding" @click="submitAdd">{{ adding ? '探测验证中…' : '添加' }}</n-button>
            <n-button size="small" @click="cancelAdd">取消</n-button>
          </div>
        </div>
        <div class="kf-flex" style="gap:6px">
          <n-button size="tiny" :disabled="addingTool === ct.key" @click="startAdd(ct.key)">+ 自定义路径</n-button>
          <n-button size="tiny" text type="error" @click="delType(ct)">删除</n-button>
        </div>
      </div>
    </n-card>

    <n-card size="small" style="margin-bottom:14px">
      <template #header><div class="kf-flex"><b>环境端口径（按语言预设）</b><n-tag size="tiny" :bordered="false" type="info">{{ targetLabel }}</n-tag></div></template>
      <n-tabs v-model:value="activeTab" type="line" animated>
        <n-tab-pane v-for="s in stacks" :key="s.key" :name="s.key" :tab="s.label">
          <div class="kf-muted" style="margin-bottom:14px">{{ s.desc }}</div>
          <n-grid :cols="2" :x-gap="14" :y-gap="14">
            <n-gi v-for="p in s.plugins" :key="p.key">
              <n-card size="small" embedded>
                <div class="kf-flex" style="justify-content:space-between;margin-bottom:10px">
                  <b style="font-size:14px">{{ p.name }}</b>
                </div>
                <div style="margin-bottom:10px">
                  <div class="kf-muted" style="margin-bottom:6px">支持版本（可多版本按需选择）</div>
                  <div class="kf-flex" style="gap:6px;margin-bottom:10px">
                    <n-tag v-for="v in p.options" :key="v" size="small" :bordered="false"
                      :type="selected[s.key][p.key] === v ? 'primary' : 'default'" style="cursor:pointer"
                      @click="selected[s.key][p.key] = v">{{ v }}</n-tag>
                  </div>
                  <n-select :value="selected[s.key][p.key]" :options="p.options.map(o => ({ label: o, value: o }))"
                    :filterable="!!p.allowCustom" :tag="!!p.allowCustom" clearable size="small"
                    placeholder="选择或输入版本（留空则不检查）" @update:value="(v: string | null) => selected[s.key][p.key] = v || ''" />
                </div>
                <div class="kf-flex" style="margin:8px 0">
                  <n-tag size="small" :bordered="false" :type="matchState(p, s.key).type">{{ matchState(p, s.key).label }}</n-tag>
                  <span class="kf-muted">{{ matchState(p, s.key).detail }}</span>
                </div>
                <div class="kf-muted">{{ p.envHint }}</div>
              </n-card>
            </n-gi>
          </n-grid>
          <n-card size="small" embedded style="margin-top:14px">
            <div>
              <b>生成的流水线默认参数</b>
              <div class="kf-muted" style="margin-top:4px">构建命令：<code class="kf-mono">{{ s.buildCmd }}</code> · 制品路径：<code class="kf-mono">{{ s.artifacts }}</code></div>
            </div>
          </n-card>
        </n-tab-pane>
      </n-tabs>
    </n-card>

    <n-card size="small">
      <template #header><div class="kf-flex"><b>凭据库（AES-256-GCM 加密，只写不回显）</b></div></template>
      <template #header-extra>
        <n-button v-if="session.role === 'admin'" size="small" type="primary" @click="showAddCred = true">新增凭据</n-button>
      </template>
      <n-table :bordered="false" :single-line="false" size="small">
        <thead><tr><th v-for="c in credentialCols" :key="c.key">{{ c.title }}</th></tr></thead>
        <tbody>
          <tr v-for="c in creds" :key="c.id">
            <td>{{ c.name }}</td><td>{{ c.scope }}</td><td>{{ c.hint }}</td><td class="kf-muted">{{ toLocal(c.updated_at) }}</td>
            <td><n-button v-if="session.role === 'admin'" size="tiny" text type="error" @click="delCred(c.id)">删除</n-button></td>
          </tr>
          <tr v-if="!creds.length"><td colspan="5" class="kf-muted">还没有凭据，点击右上角「新增凭据」添加</td></tr>
        </tbody>
      </n-table>
      <div class="kf-muted" style="margin-top:10px">流水线环境变量中使用 cred:&lt;凭据ID&gt; 引用密文，执行时注入进程环境并在日志中自动脱敏为 ***。</div>
    </n-card>
      </section>
    </div>

    <n-modal v-model:show="showAddType" style="width:480px">
      <n-card title="新增自定义插件类型" :bordered="false" size="small">
        <n-form label-width="100" size="small">
          <n-form-item label="插件标识"><n-input v-model:value="newType.key" placeholder="如 python / pnpm / gradle（小写字母开头）" class="kf-mono" /></n-form-item>
          <n-form-item label="显示名称"><n-input v-model:value="newType.label" placeholder="如 Python" /></n-form-item>
          <n-form-item label="可执行文件名"><n-input v-model:value="newType.bin" placeholder="如 python3（PATH 中查找）" class="kf-mono" /></n-form-item>
          <n-form-item label="版本探测参数"><n-input v-model:value="newType.version_args" placeholder="--version" class="kf-mono" /></n-form-item>
        </n-form>
        <div class="kf-muted" style="font-size:12px">保存后可在「自定义插件类型」里添加自定义目录；工作流「工具链版本」会出现该插件，按版本号前缀匹配（如要求 3.11 匹配 3.11.x）。</div>
        <template #footer><div class="kf-flex" style="justify-content:flex-end">
          <n-button size="small" @click="showAddType = false">取消</n-button>
          <n-button size="small" type="primary" :loading="savingType" @click="saveType">保存</n-button>
        </div></template>
      </n-card>
    </n-modal>

    <n-modal v-model:show="showAddCred" style="width:440px">
      <n-card title="新增凭据" :bordered="false" size="small">
        <n-form label-width="90" size="small">
          <n-form-item label="名称"><n-input v-model:value="newCred.name" placeholder="GIT_TOKEN" /></n-form-item>
          <n-form-item label="所属项目"><n-select v-model:value="newCred.project_id" :options="projects.map(p => ({ label: p.name, value: p.id }))" clearable placeholder="全团队通用" /></n-form-item>
          <n-form-item label="密文值"><n-input v-model:value="newCred.value" type="password" show-password-on="click" /></n-form-item>
        </n-form>
        <template #footer><div class="kf-flex" style="justify-content:flex-end">
          <n-button size="small" @click="showAddCred = false">取消</n-button><n-button size="small" type="primary" @click="saveCred">加密保存</n-button>
        </div></template>
      </n-card>
    </n-modal>
  </div>
</template>

<style scoped>
.tc-grid { display: flex; flex-direction: column; }
.tc-row { display: grid; grid-template-columns: 150px 1fr auto; gap: 10px; align-items: flex-start; padding: 9px 0; border-bottom: 1px dashed var(--kf-border); }
.tc-row:last-child { border-bottom: none; }
.tc-label { display: flex; flex-direction: column; gap: 2px; color: var(--kf-ink); }
.tc-label .kf-muted { font-size: 11px; }
.tc-list { display: flex; flex-direction: column; gap: 5px; min-width: 0; }
.tc-item { display: flex; align-items: center; gap: 8px; min-width: 0; }
.tc-path { font-size: 11px; color: var(--kf-muted); overflow: hidden; text-overflow: ellipsis; white-space: nowrap; flex: 1; min-width: 0; }
.tc-add-form { display: flex; gap: 6px; align-items: center; }
.srv-block { padding: 8px 0; border-top: 1px dashed var(--kf-border); }
.srv-block:first-of-type { border-top: none; }
.env-layout { display: flex; gap: 14px; align-items: stretch; }
.env-side { width: 220px; flex: 0 0 220px; background: var(--kf-surface); border: 1px solid var(--kf-border); border-radius: var(--kf-radius); overflow: hidden; display: flex; flex-direction: column; min-height: 360px; box-shadow: var(--kf-shadow-sm); }
.env-side-hd { padding: 10px 12px; border-bottom: 1px solid var(--kf-border); display: flex; flex-direction: column; gap: 2px; color: var(--kf-ink); }
.env-side-list { padding: 8px; flex: 1; overflow: auto; }
.env-item { display: flex; align-items: center; gap: 7px; padding: 7px 9px; border-radius: var(--kf-radius-sm); cursor: pointer; font-size: 13px; color: var(--kf-ink-2); transition: background-color .12s, color .12s; }
.env-item:hover { background: var(--kf-surface-soft); color: var(--kf-ink); }
.env-item.active { background: var(--kf-primary-soft); color: var(--kf-primary); font-weight: 600; }
.env-name { flex: 1; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
.env-group { font-size: 11px; color: var(--kf-muted); padding: 8px 9px 4px; }
.mini { font-size: 11px; padding: 0 6px; border-radius: 4px; background: var(--kf-surface-soft); color: var(--kf-muted); font-weight: 500; border: 1px solid var(--kf-border); }
.dot { width: 7px; height: 7px; border-radius: 50%; flex: 0 0 7px; background: var(--kf-border-strong); }
.dot.ok { background: #16a34a; } .dot.bad { background: #ef4444; } .dot.wait { background: #f59e0b; }
.env-detail { flex: 1; min-width: 0; }
@media (max-width: 1000px) { .env-layout { flex-direction: column; } .env-side { width: 100%; flex-basis: auto; } }
</style>
