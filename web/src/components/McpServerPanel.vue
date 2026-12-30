<script setup lang="ts">
import { computed, onMounted, reactive, ref } from 'vue'
import { useDialog, useMessage } from 'naive-ui'
import {
  Activity,
  Copy,
  Eye,
  EyeOff,
  KeyRound,
  PlugZap,
  RefreshCw,
  Save,
  ShieldCheck,
  Terminal,
  Trash2,
} from 'lucide-vue-next'
import { api, errMsg } from '@/api'
import { confirmDialog } from '@/confirm'
import { toLocal } from '@/time'

interface McpConfigState {
  enabled: boolean
  policy: 'readonly' | 'standard'
  token_hint: string
  token: string
  project_scope: 'all' | 'selected'
  allowed_project_ids: string[]
  origin_strict: boolean
  allowed_origins: string[]
  active_sessions_count: number
  updated_at: string
  is_admin: boolean
  tools: string[]
}

interface McpSessionItem {
  id: string
  trace_id: string
  client_name: string
  protocol_version: string
  created_at: string
  last_seen_at: string
}

const emit = defineEmits<{
  (e: 'open-trace', kind: 'mcp', traceId: string): void
}>()

const message = useMessage()
const dialog = useDialog()

const loading = ref(false)
const saving = ref(false)
const rotating = ref(false)
const revealToken = ref(false)
const snippetTab = ref<'json' | 'toml' | 'curl'>('json')
const clientName = ref('claude-code')
const inlineToken = ref(false)
const originsText = ref('')

const projects = ref<Array<{ id: string; name: string }>>([])
const sessions = ref<McpSessionItem[]>([])

const cfg = reactive<McpConfigState>({
  enabled: false,
  policy: 'readonly',
  token_hint: '',
  token: '',
  project_scope: 'all',
  allowed_project_ids: [],
  origin_strict: true,
  allowed_origins: [],
  active_sessions_count: 0,
  updated_at: '',
  is_admin: false,
  tools: [],
})

const isAdmin = computed(() => cfg.is_admin)
const baseEndpoint = computed(() => `${window.location.origin}/mcp`)
const endpointWithClient = computed(() => {
  const c = clientName.value.trim()
  return c ? `${baseEndpoint.value}?client=${encodeURIComponent(c)}` : baseEndpoint.value
})

const displayToken = computed(() => {
  if (isAdmin.value && revealToken.value && cfg.token) return cfg.token
  return cfg.token_hint || 'kf_mcp_•••'
})

const snippetTokenValue = computed(() => {
  if (inlineToken.value && isAdmin.value && cfg.token) return cfg.token
  return '${KUNAIFLOW_MCP_TOKEN}'
})

const projectOptions = computed(() => projects.value.map(p => ({ label: p.name, value: p.id })))

const activeSnippet = computed(() => {
  const url = endpointWithClient.value
  const tok = snippetTokenValue.value
  if (snippetTab.value === 'toml') {
    const authLine = inlineToken.value && isAdmin.value && cfg.token
      ? `http_headers = { Authorization = "Bearer ${cfg.token}" }`
      : `bearer_token_env_var = "KUNAIFLOW_MCP_TOKEN"`
    return `[mcp_servers.kunaiflow]\nurl = "${url}"\n${authLine}\n`
  }
  if (snippetTab.value === 'curl') {
    return `curl -i -X POST "${url}" \\\n  -H "Authorization: Bearer ${tok}" \\\n  -H "Content-Type: application/json" \\\n  -H "Accept: application/json, text/event-stream" \\\n  -d '{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-03-26","capabilities":{},"clientInfo":{"name":"${clientName.value.trim() || 'curl'}","version":"1.0"}}}'`
  }
  return JSON.stringify(
    {
      mcpServers: {
        kunaiflow: {
          type: 'http',
          url,
          headers: {
            Authorization: `Bearer ${tok}`,
          },
        },
      },
    },
    null,
    2,
  )
})

function applyConfig(res: any) {
  cfg.enabled = !!res?.enabled
  cfg.policy = res?.policy === 'standard' ? 'standard' : 'readonly'
  cfg.token_hint = res?.token_hint || ''
  cfg.token = res?.token || ''
  cfg.project_scope = res?.project_scope === 'selected' ? 'selected' : 'all'
  cfg.allowed_project_ids = Array.isArray(res?.allowed_project_ids) ? [...res.allowed_project_ids] : []
  cfg.origin_strict = res?.origin_strict !== false
  cfg.allowed_origins = Array.isArray(res?.allowed_origins) ? [...res.allowed_origins] : []
  cfg.active_sessions_count = Number(res?.active_sessions_count || 0)
  cfg.updated_at = res?.updated_at || ''
  cfg.is_admin = !!res?.is_admin
  cfg.tools = Array.isArray(res?.tools) ? [...res.tools] : []
  originsText.value = cfg.allowed_origins.join('\n')
  if (!cfg.is_admin) {
    inlineToken.value = false
    revealToken.value = false
  }
}

async function loadAll() {
  loading.value = true
  try {
    const [cfgRes, sessRes, projRes] = await Promise.all([
      api.get('/mcp-server/config'),
      api.get('/mcp-server/sessions').catch(() => ({ items: [] })),
      api.get('/projects').catch(() => []),
    ])
    applyConfig(cfgRes)
    sessions.value = Array.isArray(sessRes?.items) ? sessRes.items : []
    projects.value = Array.isArray(projRes)
      ? projRes.map((p: any) => ({ id: p.id, name: p.name }))
      : []
  } catch (e) {
    message.error(errMsg(e))
  } finally {
    loading.value = false
  }
}

async function saveConfig(overrideEnabled?: boolean) {
  if (!isAdmin.value) return
  saving.value = true
  try {
    const allowedOrigins = originsText.value
      .split(/\r?\n|,/)
      .map(s => s.trim())
      .filter(Boolean)
    const nextEnabled = overrideEnabled !== undefined ? overrideEnabled : cfg.enabled
    const res = await api.put('/mcp-server/config', {
      enabled: nextEnabled,
      policy: cfg.policy,
      project_scope: cfg.project_scope,
      allowed_project_ids: cfg.allowed_project_ids,
      origin_strict: cfg.origin_strict,
      allowed_origins: allowedOrigins,
    })
    applyConfig(res)
    if (!nextEnabled) sessions.value = []
    message.success(overrideEnabled !== undefined ? (nextEnabled ? '已启用 MCP 服务' : '已停用 MCP 服务并断开活跃会话') : 'MCP 服务配置已保存')
  } catch (e) {
    message.error(errMsg(e))
  } finally {
    saving.value = false
  }
}

async function onToggleEnabled(val: boolean) {
  await saveConfig(val)
}

async function onRotateToken() {
  if (!isAdmin.value) return
  const ok = await confirmDialog(dialog, {
    title: '轮换 MCP Bearer Token',
    content: '轮换后旧令牌立即失效，所有当前活跃的外部 MCP 会话会被强制断开。请确认是否继续？',
    positiveText: '立即轮换',
    negativeText: '取消',
  })
  if (!ok) return
  rotating.value = true
  try {
    const res = await api.post('/mcp-server/rotate-token')
    cfg.token = res?.token || ''
    cfg.token_hint = res?.token_hint || ''
    revealToken.value = true
    sessions.value = []
    cfg.active_sessions_count = 0
    message.success(`已生成新令牌（已断开 ${res?.disconnected ?? 0} 个旧会话）`)
  } catch (e) {
    message.error(errMsg(e))
  } finally {
    rotating.value = false
  }
}

async function kickSession(s: McpSessionItem) {
  if (!isAdmin.value) return
  try {
    await api.del(`/mcp-server/sessions/${s.id}`)
    sessions.value = sessions.value.filter(x => x.id !== s.id)
    cfg.active_sessions_count = sessions.value.length
    message.success(`已断开客户端「${s.client_name}」`)
  } catch (e) {
    message.error(errMsg(e))
  }
}

async function copyText(text: string, label: string) {
  if (!text) return
  try {
    await navigator.clipboard.writeText(text)
    message.success(`已复制${label}`)
  } catch {
    message.error('复制失败，请手动选中复制')
  }
}

onMounted(loadAll)
</script>

<template>
  <n-spin :show="loading">
    <div class="mcp-panel">
      <!-- 顶部状态与凭据卡 -->
      <div class="mcp-card">
        <div class="mcp-status-hd">
          <div class="mcp-status-left">
            <div class="mcp-status-title">
              <PlugZap :size="17" class="mcp-ico" />
              <span>对外 Streamable HTTP MCP 服务</span>
              <span class="mcp-live-pill" :class="{ on: cfg.enabled }">
                <span class="mcp-dot"></span>
                {{ cfg.enabled ? `运行中 · ${cfg.active_sessions_count} 个活跃会话` : '已停用' }}
              </span>
            </div>
            <div class="mcp-status-sub">
              直接挂载于 KunAIFlow 控制面 <code>/mcp</code>，兼容 Claude Code、Cursor、Antigravity 与 Codex CLI。
            </div>
          </div>
          <div class="kf-flex">
            <n-button size="small" :loading="loading" @click="loadAll">
              <template #icon><RefreshCw :size="13.5" /></template>
              刷新
            </n-button>
            <n-switch
              :value="cfg.enabled"
              :disabled="!isAdmin || saving"
              @update:value="onToggleEnabled"
            >
              <template #checked>已启用</template>
              <template #unchecked>已关闭</template>
            </n-switch>
          </div>
        </div>

        <div class="mcp-kv-grid">
          <div class="mcp-kv-row">
            <span class="mcp-kv-label">端点地址</span>
            <div class="mcp-kv-val kf-mono">{{ baseEndpoint }}</div>
            <n-button size="tiny" secondary @click="copyText(baseEndpoint, '端点地址')">
              <template #icon><Copy :size="12" /></template>
              复制
            </n-button>
          </div>

          <div class="mcp-kv-row">
            <span class="mcp-kv-label">Bearer Token</span>
            <div class="mcp-kv-val kf-mono">{{ displayToken }}</div>
            <template v-if="isAdmin">
              <n-button size="tiny" quaternary :title="revealToken ? '隐藏明文' : '显示明文'" @click="revealToken = !revealToken">
                <template #icon>
                  <EyeOff v-if="revealToken" :size="13" />
                  <Eye v-else :size="13" />
                </template>
              </n-button>
              <n-button size="tiny" secondary @click="copyText(cfg.token, ' Bearer Token')">
                <template #icon><Copy :size="12" /></template>
                复制
              </n-button>
              <n-button size="tiny" type="warning" secondary :loading="rotating" @click="onRotateToken">
                <template #icon><KeyRound :size="12" /></template>
                轮换
              </n-button>
            </template>
            <span v-else class="kf-muted" style="font-size:11.5px">仅管理员可查看或轮换</span>
          </div>
        </div>
      </div>

      <!-- 权限策略与安全边界 -->
      <div class="mcp-card">
        <div class="mcp-sec-hd">
          <div>
            <div class="mcp-sec-title">访问策略与安全边界</div>
            <div class="mcp-sec-sub">遵循最小权限原则：不暴露工作流修改/删除及人工审批门禁放行工具。</div>
          </div>
          <n-button v-if="isAdmin" size="small" type="primary" :loading="saving" @click="saveConfig()">
            <template #icon><Save :size="13.5" /></template>
            保存策略
          </n-button>
        </div>

        <div class="policy-grid">
          <button
            type="button"
            class="policy-card"
            :class="{ active: cfg.policy === 'readonly' }"
            :disabled="!isAdmin"
            @click="isAdmin && (cfg.policy = 'readonly')"
          >
            <div class="policy-card-hd">
              <ShieldCheck :size="15" />
              <b>只读模式 (readonly)</b>
              <n-tag size="tiny" :bordered="false" type="success">推荐</n-tag>
            </div>
            <div class="policy-card-desc">
              仅开放 9 个查询与预检工具：项目、流水线 YAML、Dry-Run 静态预检、运行状态、脱敏日志、服务器与探针快照。
            </div>
          </button>

          <button
            type="button"
            class="policy-card"
            :class="{ active: cfg.policy === 'standard' }"
            :disabled="!isAdmin"
            @click="isAdmin && (cfg.policy = 'standard')"
          >
            <div class="policy-card-hd">
              <Terminal :size="15" />
              <b>标准模式 (standard)</b>
              <n-tag size="tiny" :bordered="false" type="info">含触发运行</n-tag>
            </div>
            <div class="policy-card-desc">
              在只读工具基础上开放 <code>trigger_pipeline</code>，允许外部 AI 助手在授权项目范围内触发流水线运行并写入审计。
            </div>
          </button>
        </div>

        <div class="mcp-tools-bar">
          <span class="mcp-tools-label">当前暴露工具 ({{ cfg.tools.length }})：</span>
          <div class="mcp-tool-chips">
            <span v-for="t in cfg.tools" :key="t" class="mcp-tool-chip kf-mono" :class="{ write: t === 'trigger_pipeline' }">
              {{ t }}
            </span>
          </div>
        </div>

        <div class="scope-grid">
          <div class="scope-col">
            <div class="scope-label">项目授权范围</div>
            <n-radio-group v-model:value="cfg.project_scope" :disabled="!isAdmin" size="small">
              <n-radio-button value="all">全部项目</n-radio-button>
              <n-radio-button value="selected">仅指定项目</n-radio-button>
            </n-radio-group>
            <n-select
              v-if="cfg.project_scope === 'selected'"
              v-model:value="cfg.allowed_project_ids"
              multiple
              filterable
              size="small"
              :disabled="!isAdmin"
              :options="projectOptions"
              placeholder="选择允许外部 MCP 访问的项目…"
              style="margin-top:8px"
            />
          </div>

          <div class="scope-col">
            <div class="scope-label-row">
              <span class="scope-label">Origin 严格校验（防跨站请求）</span>
              <n-switch v-model:value="cfg.origin_strict" :disabled="!isAdmin" size="small" />
            </div>
            <n-input
              v-model:value="originsText"
              type="textarea"
              :rows="2"
              size="small"
              class="kf-mono"
              :disabled="!isAdmin || !cfg.origin_strict"
              placeholder="每行一个额外允许的 Origin（如 https://cursor.internal），本机与同源默认放行"
            />
          </div>
        </div>
      </div>

      <!-- 多客户端配置片段 -->
      <div class="mcp-card">
        <div class="mcp-sec-hd">
          <div>
            <div class="mcp-sec-title">客户端接入配置</div>
            <div class="mcp-sec-sub">可自定义 <code>?client=</code> 标识以便在调用追踪中区分不同终端工具。</div>
          </div>
          <div class="kf-flex" style="flex-wrap:wrap">
            <n-input v-model:value="clientName" size="small" placeholder="客户端标识" style="width:150px" />
            <n-checkbox v-if="isAdmin" v-model:checked="inlineToken" size="small">内联明文 Token</n-checkbox>
            <n-button size="small" type="primary" secondary @click="copyText(activeSnippet, '配置片段')">
              <template #icon><Copy :size="13" /></template>
              复制配置
            </n-button>
          </div>
        </div>

        <n-tabs v-model:value="snippetTab" type="segment" size="small" style="max-width:460px;margin-bottom:10px">
          <n-tab-pane name="json" tab="JSON (Claude / Cursor / Agy)" />
          <n-tab-pane name="toml" tab="TOML (Codex)" />
          <n-tab-pane name="curl" tab="curl 自检" />
        </n-tabs>

        <pre class="mcp-codebox kf-mono">{{ activeSnippet }}</pre>
      </div>

      <!-- 活跃会话列表 -->
      <div class="mcp-card">
        <div class="mcp-sec-hd">
          <div>
            <div class="mcp-sec-title">活跃 MCP 会话 ({{ sessions.length }})</div>
            <div class="mcp-sec-sub">空闲 30 分钟自动回收；点击链路 ID 可直达调用追踪时间轴。</div>
          </div>
        </div>

        <div v-if="!sessions.length" class="mcp-empty-row">暂无活跃连接</div>
        <div v-else class="mcp-table-wrap">
          <table class="mcp-table">
            <thead>
              <tr>
                <th>客户端</th>
                <th>链路 ID</th>
                <th>协议版本</th>
                <th>连接时间</th>
                <th>最近活跃</th>
                <th v-if="isAdmin" style="width:80px">操作</th>
              </tr>
            </thead>
            <tbody>
              <tr v-for="s in sessions" :key="s.id">
                <td><b>{{ s.client_name }}</b></td>
                <td>
                  <button
                    type="button"
                    class="trace-link-pill kf-mono"
                    @click="emit('open-trace', 'mcp', s.trace_id)"
                  >
                    <Activity :size="11" />
                    {{ s.trace_id }}
                  </button>
                </td>
                <td class="kf-mono">{{ s.protocol_version }}</td>
                <td class="kf-muted">{{ toLocal(s.created_at) }}</td>
                <td class="kf-muted">{{ toLocal(s.last_seen_at) }}</td>
                <td v-if="isAdmin">
                  <n-button size="tiny" type="error" quaternary @click="kickSession(s)">
                    <template #icon><Trash2 :size="12" /></template>
                    断开
                  </n-button>
                </td>
              </tr>
            </tbody>
          </table>
        </div>
      </div>
    </div>
  </n-spin>
</template>

<style scoped>
.mcp-panel { display: flex; flex-direction: column; gap: 11px; }
.mcp-card { border: 1px solid var(--kf-border); border-radius: var(--kf-radius); background: var(--kf-surface); padding: 12px 14px; display: flex; flex-direction: column; gap: 9px; }
.mcp-status-hd { display: flex; align-items: flex-start; justify-content: space-between; gap: 12px; flex-wrap: wrap; }
.mcp-status-left { display: flex; flex-direction: column; gap: 4px; min-width: 240px; flex: 1; }
.mcp-status-title { display: flex; align-items: center; gap: 8px; flex-wrap: wrap; font-size: 14.5px; font-weight: 650; color: var(--kf-ink); }
.mcp-ico { color: var(--kf-primary); }
.mcp-status-sub { font-size: 12px; color: var(--kf-muted); }
.mcp-status-sub code { background: var(--kf-surface-soft); padding: 1px 5px; border-radius: 4px; }

.mcp-live-pill { display: inline-flex; align-items: center; gap: 5px; font-size: 11px; font-weight: 600; padding: 2px 8px; border-radius: 99px; background: var(--kf-surface-soft); border: 1px solid var(--kf-border); color: var(--kf-muted); }
.mcp-live-pill.on { background: var(--kf-success-bg); border-color: var(--kf-success-border); color: var(--kf-success-ink); }
.mcp-dot { width: 6.5px; height: 6.5px; border-radius: 50%; background: currentColor; }

.mcp-kv-grid { display: grid; grid-template-columns: repeat(2, minmax(0, 1fr)); gap: 8px; }
@media (max-width: 980px) { .mcp-kv-grid { grid-template-columns: 1fr; } }
.mcp-kv-row { display: flex; align-items: center; gap: 8px; padding: 6px 10px; border-radius: 7px; background: var(--kf-surface-soft); border: 1px solid var(--kf-border); min-width: 0; }
.mcp-kv-label { width: 88px; font-size: 12px; font-weight: 600; color: var(--kf-ink-2); flex-shrink: 0; }
.mcp-kv-val { flex: 1; min-width: 0; font-size: 12px; color: var(--kf-ink); overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }

.mcp-sec-hd { display: flex; align-items: center; justify-content: space-between; gap: 12px; flex-wrap: wrap; }
.mcp-sec-title { font-size: 13.5px; font-weight: 650; color: var(--kf-ink); }
.mcp-sec-sub { font-size: 12px; color: var(--kf-muted); margin-top: 2px; }
.mcp-sec-sub code { background: var(--kf-surface-soft); padding: 0 4px; border-radius: 4px; }

.policy-grid { display: grid; grid-template-columns: repeat(auto-fit, minmax(260px, 1fr)); gap: 10px; }
.policy-card { text-align: left; border: 1px solid var(--kf-border); background: var(--kf-surface-soft); border-radius: 8px; padding: 9px 11px; cursor: pointer; display: flex; flex-direction: column; gap: 4px; transition: all 0.14s; }
.policy-card:hover:not(:disabled) { border-color: var(--kf-border-strong); }
.policy-card.active { border-color: var(--kf-primary); background: var(--kf-primary-soft); }
.policy-card:disabled { cursor: default; opacity: 0.85; }
.policy-card-hd { display: flex; align-items: center; gap: 7px; font-size: 13px; color: var(--kf-ink); }
.policy-card-desc { font-size: 11.5px; color: var(--kf-ink-2); line-height: 1.5; }
.policy-card-desc code { background: var(--kf-surface); padding: 0 4px; border-radius: 4px; }

.mcp-tools-bar { display: flex; align-items: flex-start; gap: 8px; flex-wrap: wrap; }
.mcp-tools-label { font-size: 11.5px; color: var(--kf-muted); padding-top: 3px; white-space: nowrap; }
.mcp-tool-chips { display: flex; flex-wrap: wrap; gap: 5px; }
.mcp-tool-chip { font-size: 11px; padding: 2px 7px; border-radius: 5px; background: var(--kf-surface-soft); border: 1px solid var(--kf-border); color: var(--kf-ink-2); }
.mcp-tool-chip.write { background: var(--kf-warn-bg); border-color: var(--kf-warn-border); color: var(--kf-warn-ink); }

.scope-grid { display: grid; grid-template-columns: repeat(auto-fit, minmax(260px, 1fr)); gap: 14px; padding-top: 4px; border-top: 1px dashed var(--kf-border); }
.scope-col { display: flex; flex-direction: column; gap: 6px; }
.scope-label-row { display: flex; align-items: center; justify-content: space-between; }
.scope-label { font-size: 12px; font-weight: 600; color: var(--kf-ink-2); }

.mcp-codebox { margin: 0; padding: 10px 12px; border-radius: 8px; background: var(--kf-code-bg); border: 1px solid var(--kf-code-border); color: var(--kf-code-ink); font-size: 11.5px; line-height: 1.5; overflow-x: auto; white-space: pre; }

.mcp-empty-row { text-align: center; padding: 20px; font-size: 12px; color: var(--kf-muted); }
.mcp-table-wrap { overflow-x: auto; }
.mcp-table { width: 100%; border-collapse: collapse; font-size: 12px; }
.mcp-table th { text-align: left; font-weight: 600; color: var(--kf-muted); padding: 7px 10px; border-bottom: 1px solid var(--kf-border); background: var(--kf-surface-soft); }
.mcp-table td { padding: 8px 10px; border-bottom: 1px solid var(--kf-border); color: var(--kf-ink); }
.mcp-table tr:last-child td { border-bottom: none; }

.trace-link-pill { display: inline-flex; align-items: center; gap: 4px; border: 1px solid var(--kf-border); background: var(--kf-mcp-badge-bg); color: var(--kf-mcp-badge-ink); border-radius: 99px; padding: 1px 8px; font-size: 11px; cursor: pointer; }
.trace-link-pill:hover { border-color: var(--kf-primary-border); }
</style>
