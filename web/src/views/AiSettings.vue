<script setup lang="ts">
import { computed, h, onMounted, reactive, ref, watch } from 'vue'
import { useRoute, useRouter } from 'vue-router'
import { useDialog, useMessage, type DropdownOption } from 'naive-ui'
import {
  Activity,
  Bot,
  Check,
  ChevronDown,
  ChevronRight,
  Copy,
  Edit3,
  MoreHorizontal,
  PlugZap,
  Plus,
  RefreshCw,
  ShieldAlert,
  Sparkles,
  Terminal,
  Trash2,
} from 'lucide-vue-next'
import { api, errMsg } from '@/api'
import { confirmDialog } from '@/confirm'
import {
  AI_PROVIDER_PRESETS,
  AI_WINDOW_STOPS,
  activeAiLabel,
  aiState,
  formatWindowCompact,
  isLocalBaseUrl,
  loadAiSettings,
  loadLocalClis,
  resolveBrandFromCommand,
  resolveBrandFromProvider,
  sanitizeEndpointLabel,
  type AiProviderItem,
  type AiProviderPreset,
  type LocalCliOption,
} from '@/ai'
import AiBrandMark from '@/components/ai/AiBrandMark.vue'
import McpServerPanel from '@/components/ai/McpServerPanel.vue'
import CallTracesPanel from '@/components/ai/CallTracesPanel.vue'

const route = useRoute()
const router = useRouter()
const message = useMessage()
const dialog = useDialog()

type CenterTab = 'models' | 'mcp' | 'traces'
function parseCenterTab(raw: unknown): CenterTab {
  if (raw === 'mcp') return 'mcp'
  if (raw === 'traces') return 'traces'
  return 'models'
}
const centerTab = ref<CenterTab>(parseCenterTab(route.query.tab))
const traceKind = ref<'ai' | 'mcp'>(route.query.kind === 'mcp' ? 'mcp' : 'ai')
const traceId = ref<string>(typeof route.query.trace === 'string' ? route.query.trace : '')

watch(centerTab, (t) => {
  if (route.query.tab !== t) {
    router.replace({ query: { ...route.query, tab: t } })
  }
})
watch(() => route.query, (q) => {
  const next = parseCenterTab(q.tab)
  if (next !== centerTab.value) centerTab.value = next
  traceKind.value = q.kind === 'mcp' ? 'mcp' : 'ai'
  traceId.value = typeof q.trace === 'string' ? q.trace : ''
})

function openTraceFromMcp(kind: 'mcp', id: string) {
  traceKind.value = kind
  traceId.value = id
  centerTab.value = 'traces'
  router.replace({ query: { tab: 'traces', kind, trace: id } })
}

function clearTraceQuery() {
  traceId.value = ''
  const nextQ: Record<string, any> = { ...route.query }
  delete nextQ.trace
  router.replace({ query: nextQ })
}

const activeTab = ref<'api' | 'local_cli'>('api')
const testingProviderId = ref<string | null>(null)
const savingActive = ref(false)

const settings = computed(() => aiState.settings)
const isAdmin = computed(() => !!settings.value?.is_admin)
const providers = computed(() => settings.value?.providers || [])
const currentLabel = computed(() => activeAiLabel())

// ---- 新增/编辑 API 提供商弹窗（移植自 KunTerminal provider_editor/dialog.rs）----
const showDialog = ref(false)
const editingId = ref<string | null>(null)
const savingDraft = ref(false)
const probingKind = ref<'test' | 'fetch' | null>(null)
const modelManual = ref(false)
const advancedOpen = ref(false)
const probeFeedback = ref<{ ok: boolean; text: string } | null>(null)

interface HeaderRow {
  name: string
  value: string
  saved: boolean
}

const draft = reactive({
  kind: 'openai',
  name: 'OpenAI',
  base_url: 'https://api.openai.com',
  api_key: '',
  has_saved_key: false,
  clear_api_key: false,
  default_model: '',
  models: [] as string[],
  context_window: 128_000,
  timeout_secs: 90 as number | null,
  multi_modal: false,
  set_active: false,
  headers: [] as HeaderRow[],
})

const draftIsLocal = computed(() => isLocalBaseUrl(draft.base_url))
const draftKeyLabel = computed(() => {
  if (draft.clear_api_key) return 'API 密钥（保存后清除）'
  if (!draft.api_key && draft.has_saved_key) return 'API 密钥 · 已保存（留空保留原值）'
  if (draftIsLocal.value) return 'API 密钥（可选）'
  return 'API 密钥'
})

const modelSelectOptions = computed(() => {
  const list = [...draft.models]
  if (draft.default_model && !list.includes(draft.default_model)) {
    list.unshift(draft.default_model)
  }
  return list.map(m => ({ label: m, value: m }))
})

const windowSliderIndex = computed({
  get() {
    const val = draft.context_window || 128_000
    let best = 0
    let bestDiff = Infinity
    AI_WINDOW_STOPS.forEach((s, i) => {
      const diff = Math.abs(Math.log(s.tokens) - Math.log(Math.max(val, 1)))
      if (diff < bestDiff) { bestDiff = diff; best = i }
    })
    return best
  },
  set(idx: number) {
    const stop = AI_WINDOW_STOPS[Math.max(0, Math.min(AI_WINDOW_STOPS.length - 1, Math.round(idx)))]
    if (stop) draft.context_window = stop.tokens
  },
})

function isPresetName(name: string) {
  return AI_PROVIDER_PRESETS.some(p => p.label === name.trim()) || name.trim() === '自定义'
}

function applyPreset(preset: AiProviderPreset) {
  draft.kind = preset.kind
  if (!editingId.value || !draft.name.trim() || isPresetName(draft.name)) {
    draft.name = preset.label
  }
  if (preset.baseUrl) {
    draft.base_url = preset.baseUrl
  }
  probeFeedback.value = null
}

function openCreateDialog() {
  editingId.value = null
  const first = AI_PROVIDER_PRESETS[0]
  draft.kind = first.kind
  draft.name = first.label
  draft.base_url = first.baseUrl
  draft.api_key = ''
  draft.has_saved_key = false
  draft.clear_api_key = false
  draft.default_model = ''
  draft.models = []
  draft.context_window = 128_000
  draft.timeout_secs = 90
  draft.multi_modal = false
  draft.set_active = providers.value.length === 0
  draft.headers = []
  modelManual.value = true
  advancedOpen.value = false
  probeFeedback.value = null
  showDialog.value = true
}

function openEditDialog(p: AiProviderItem) {
  editingId.value = p.id
  draft.kind = p.kind || 'custom'
  draft.name = p.name
  draft.base_url = p.base_url
  draft.api_key = ''
  draft.has_saved_key = p.has_api_key
  draft.clear_api_key = false
  draft.default_model = p.default_model || p.models[0] || ''
  draft.models = [...(p.models || [])]
  draft.context_window = p.context_window || 128_000
  draft.timeout_secs = p.timeout_secs || 90
  draft.multi_modal = !!p.multi_modal
  draft.set_active = settings.value?.mode === 'api' && settings.value?.active_provider_id === p.id
  draft.headers = (p.custom_header_names || []).map(name => ({ name, value: '', saved: true }))
  modelManual.value = draft.models.length === 0
  advancedOpen.value = (p.custom_header_names?.length || 0) > 0 || (!!p.timeout_secs && p.timeout_secs !== 90)
  probeFeedback.value = null
  showDialog.value = true
}

function buildCustomHeadersPayload(): Record<string, string> {
  const obj: Record<string, string> = {}
  for (const row of draft.headers) {
    const k = row.name.trim()
    if (!k) continue
    obj[k] = row.value
  }
  return obj
}

async function probeDraft(kind: 'test' | 'fetch') {
  if (!draft.base_url.trim()) {
    probeFeedback.value = { ok: false, text: '请先填写服务地址' }
    return
  }
  probingKind.value = kind
  probeFeedback.value = null
  try {
    const res = await api.post('/ai/providers/probe', {
      provider_id: editingId.value || undefined,
      base_url: draft.base_url.trim(),
      api_key: draft.clear_api_key ? '' : draft.api_key.trim() || undefined,
      timeout_secs: draft.timeout_secs || 20,
      custom_headers: buildCustomHeadersPayload(),
    })
    const list: string[] = Array.isArray(res?.models) ? res.models : []
    if (list.length) {
      const merged = [...list]
      if (draft.default_model.trim() && !merged.includes(draft.default_model.trim())) {
        merged.unshift(draft.default_model.trim())
      }
      draft.models = merged
      if (!draft.default_model.trim()) {
        draft.default_model = list[0]
      }
      if (kind === 'fetch') modelManual.value = false
    }
    const ms = res?.elapsed_ms ?? 0
    probeFeedback.value = {
      ok: true,
      text: kind === 'fetch'
        ? `已拉取 ${list.length} 个模型（${ms} ms）`
        : `连接成功 · ${ms} ms · 可用模型 ${list.length} 个`,
    }
  } catch (e) {
    probeFeedback.value = { ok: false, text: errMsg(e) }
  } finally {
    probingKind.value = null
  }
}

async function saveDraft() {
  if (!draft.name.trim()) return message.warning('请填写提供商名称')
  if (!draft.base_url.trim()) return message.warning('请填写服务地址')
  savingDraft.value = true
  try {
    const payload = {
      name: draft.name.trim(),
      kind: draft.kind,
      base_url: draft.base_url.trim(),
      api_key: draft.api_key.trim(),
      clear_api_key: draft.clear_api_key,
      default_model: draft.default_model.trim(),
      models: draft.models,
      context_window: Number(draft.context_window) || 128_000,
      timeout_secs: draft.timeout_secs ?? 90,
      multi_modal: draft.multi_modal,
      custom_headers: buildCustomHeadersPayload(),
      set_active: draft.set_active,
    }
    if (editingId.value) {
      await api.put(`/ai/providers/${editingId.value}`, payload)
      message.success('提供商配置已更新')
    } else {
      await api.post('/ai/providers', payload)
      message.success('提供商已添加，密钥已加密保存')
    }
    showDialog.value = false
    await loadAiSettings()
  } catch (e) {
    message.error(errMsg(e))
  } finally {
    savingDraft.value = false
  }
}

async function activateProvider(p: AiProviderItem) {
  savingActive.value = true
  try {
    await api.put('/ai/settings', {
      mode: 'api',
      active_provider_id: p.id,
      active_model: p.default_model || p.models[0] || '',
    })
    await loadAiSettings()
    message.success(`已切换为「${p.name}」`)
  } catch (e) {
    message.error(errMsg(e))
  } finally {
    savingActive.value = false
  }
}

async function testSavedProvider(p: AiProviderItem) {
  testingProviderId.value = p.id
  try {
    const res = await api.post('/ai/providers/probe', { provider_id: p.id })
    message.success(`「${p.name}」连接成功 · ${res.elapsed_ms} ms · ${res.count} 个模型`)
  } catch (e) {
    message.error(`「${p.name}」连接失败：${errMsg(e)}`)
  } finally {
    testingProviderId.value = null
  }
}

async function duplicateProvider(p: AiProviderItem) {
  try {
    await api.post(`/ai/providers/${p.id}/duplicate`)
    await loadAiSettings()
    message.success('已复制提供商配置')
  } catch (e) {
    message.error(errMsg(e))
  }
}

async function deleteProvider(p: AiProviderItem) {
  const ok = await confirmDialog(dialog, {
    title: '删除提供商',
    content: `确认删除「${p.name}」？删除后将自动切换至其他已配置提供商或环境变量回退。`,
    positiveText: '确认删除',
    negativeText: '取消',
  })
  if (!ok) return
  try {
    await api.del(`/ai/providers/${p.id}`)
    await loadAiSettings()
    message.success('已删除提供商')
  } catch (e) {
    message.error(errMsg(e))
  }
}

function moreOptions(p: AiProviderItem): DropdownOption[] {
  return [
    { key: 'test', label: '测试连接', icon: () => h(Activity, { size: 14 }) },
    { key: 'dup', label: '复制配置', icon: () => h(Copy, { size: 14 }) },
    { type: 'divider', key: 'd1' },
    { key: 'del', label: () => h('span', { style: 'color:var(--kf-danger-ink)' }, '删除提供商'), icon: () => h(Trash2, { size: 14, color: 'var(--kf-danger-ink)' }) },
  ]
}
function onMoreSelect(key: string, p: AiProviderItem) {
  if (key === 'test') testSavedProvider(p)
  else if (key === 'dup') duplicateProvider(p)
  else if (key === 'del') deleteProvider(p)
}

// ---- 服务端本地 CLI 配置（管理员专属）----
const selectedCliCmd = ref('claude')
const cliModelInput = ref('')
const cliEffort = ref('')
const savingCli = ref(false)

const selectedCliOption = computed<LocalCliOption | null>(
  () => aiState.localClis.find(c => c.command === selectedCliCmd.value) || aiState.localClis[0] || null
)

function selectCliCard(cli: LocalCliOption) {
  selectedCliCmd.value = cli.command
  if (settings.value?.local_command === cli.command) {
    cliModelInput.value = settings.value.local_model || ''
    cliEffort.value = settings.value.reasoning_effort || ''
  } else {
    cliModelInput.value = ''
    cliEffort.value = cli.default_effort || ''
  }
}

async function scanLocalClis(enrich: boolean) {
  await loadLocalClis(enrich)
  if (enrich) message.success('已完成本地 CLI 与模型列表扫描')
}

async function activateLocalCli() {
  if (!selectedCliOption.value?.installed) {
    return message.warning('该 CLI 未在服务端检测到')
  }
  savingCli.value = true
  try {
    await api.put('/ai/settings', {
      mode: 'local_cli',
      local_command: selectedCliOption.value.command,
      local_model: cliModelInput.value.trim(),
      reasoning_effort: cliEffort.value,
    })
    await loadAiSettings()
    message.success(`已启用服务端本地 CLI：${selectedCliOption.value.label}`)
  } catch (e) {
    message.error(errMsg(e))
  } finally {
    savingCli.value = false
  }
}

onMounted(async () => {
  await loadAiSettings()
  if (settings.value?.mode === 'local_cli') {
    activeTab.value = 'local_cli'
    selectedCliCmd.value = settings.value.local_command || 'claude'
    cliModelInput.value = settings.value.local_model || ''
    cliEffort.value = settings.value.reasoning_effort || ''
  }
  if (isAdmin.value) {
    await loadLocalClis(false)
    if (settings.value?.local_command) {
      selectedCliCmd.value = settings.value.local_command
      cliModelInput.value = settings.value.local_model || ''
      cliEffort.value = settings.value.reasoning_effort || ''
    }
  }
})
</script>

<template>
  <div class="kf-page ai-settings-page">
    <div class="ai-page-hd">
      <div class="ai-page-hd-left">
        <div class="ai-title-row">
          <Bot :size="20" class="ai-title-icon" />
          <h1>AI 与 MCP 中心</h1>
          <n-tag size="small" :bordered="false" type="info" class="ai-active-pill">
            <template #icon><Sparkles :size="12" /></template>
            当前模型：{{ currentLabel }}
          </n-tag>
        </div>
        <p class="ai-page-desc">
          统一管理大模型提供商与服务端本地 CLI、对外 Streamable HTTP MCP 服务，以及 AI / MCP 双通道调用链路追踪。所有密钥均以 AES-256-GCM 加密存储。
        </p>
      </div>
      <div v-if="centerTab === 'models'" class="kf-flex">
        <n-button v-if="activeTab === 'api'" type="primary" @click="openCreateDialog">
          <template #icon><Plus :size="15" /></template>
          新增提供商
        </n-button>
        <n-button v-else-if="isAdmin" :loading="aiState.cliLoading" @click="scanLocalClis(true)">
          <template #icon><RefreshCw :size="14" /></template>
          刷新扫描（拉取模型）
        </n-button>
      </div>
    </div>

    <div class="center-seg" role="tablist" aria-label="AI 与 MCP 中心">
      <button
        type="button"
        role="tab"
        class="center-seg-btn"
        :class="{ active: centerTab === 'models' }"
        :aria-selected="centerTab === 'models'"
        @click="centerTab = 'models'"
      >
        <Bot :size="14" />模型配置
      </button>
      <button
        type="button"
        role="tab"
        class="center-seg-btn"
        :class="{ active: centerTab === 'mcp' }"
        :aria-selected="centerTab === 'mcp'"
        @click="centerTab = 'mcp'"
      >
        <PlugZap :size="14" />MCP 服务
      </button>
      <button
        type="button"
        role="tab"
        class="center-seg-btn"
        :class="{ active: centerTab === 'traces' }"
        :aria-selected="centerTab === 'traces'"
        @click="centerTab = 'traces'"
      >
        <Activity :size="14" />调用追踪
      </button>
    </div>

    <div v-if="centerTab === 'models'" class="ai-card">
      <n-tabs v-model:value="activeTab" type="line" animated class="ai-tabs">
        <!-- Tab 1: API 提供商 -->
        <n-tab-pane name="api" tab="API 提供商">
          <n-spin :show="aiState.loading">
            <div v-if="!providers.length" class="ai-empty">
              <div class="ai-empty-icon"><Bot :size="28" /></div>
              <div class="ai-empty-title">尚未添加 API 提供商</div>
              <div class="ai-empty-desc">
                支持 OpenAI、DeepSeek、Gemini、Ollama、KunAIProxy 或任意 OpenAI 兼容接口。
                <template v-if="settings?.env_fallback?.configured">
                  <br />未添加时将默认回退至环境变量 <code>{{ settings.env_fallback.url }}</code>。
                </template>
              </div>
              <n-button type="primary" @click="openCreateDialog">
                <template #icon><Plus :size="14" /></template>
                新增提供商
              </n-button>
            </div>

            <div v-else class="provider-list">
              <div class="provider-list-hd">
                <span>已配置的提供商 ({{ providers.length }})</span>
                <span v-if="settings?.env_fallback?.configured" class="kf-muted">
                  环境变量回退：{{ settings.env_fallback.url }}
                </span>
              </div>

              <div
                v-for="p in providers"
                :key="p.id"
                class="provider-row"
                :class="{ active: settings?.mode === 'api' && settings?.active_provider_id === p.id }"
              >
                <div class="provider-row-main" @click="openEditDialog(p)">
                  <AiBrandMark
                    :brand="resolveBrandFromProvider(p.kind, p.name, p.base_url, p.models)"
                    :name="p.name"
                    :size="22"
                  />
                  <div class="provider-info">
                    <div class="provider-name">
                      {{ p.name }}
                      <n-tag v-if="p.multi_modal" size="tiny" :bordered="false">多模态</n-tag>
                    </div>
                    <div class="provider-url kf-mono">{{ sanitizeEndpointLabel(p.base_url) }}</div>
                  </div>
                  <div class="provider-model kf-mono">
                    {{ (settings?.active_provider_id === p.id && settings?.active_model) || p.default_model || p.models[0] || '未选择模型' }}
                  </div>
                  <div class="provider-meta kf-muted">
                    {{ formatWindowCompact(p.context_window) }}
                    <span v-if="p.has_api_key"> · 已存密钥</span>
                    <span v-else-if="isLocalBaseUrl(p.base_url)"> · 免密本地</span>
                  </div>
                </div>

                <div class="provider-actions">
                  <span
                    v-if="settings?.mode === 'api' && settings?.active_provider_id === p.id"
                    class="active-badge"
                  >
                    <Check :size="13" />
                    当前使用
                  </span>
                  <n-button
                    v-else
                    size="small"
                    secondary
                    :loading="savingActive"
                    @click="activateProvider(p)"
                  >设为当前</n-button>
                  <n-button size="small" quaternary title="编辑" @click="openEditDialog(p)">
                    <template #icon><Edit3 :size="14" /></template>
                  </n-button>
                  <n-dropdown trigger="click" placement="bottom-end" :options="moreOptions(p)" @select="(k: string) => onMoreSelect(k, p)">
                    <n-button size="small" quaternary :loading="testingProviderId === p.id" title="更多操作">
                      <template #icon><MoreHorizontal :size="15" /></template>
                    </n-button>
                  </n-dropdown>
                </div>
              </div>
            </div>
          </n-spin>
        </n-tab-pane>

        <!-- Tab 2: 服务端本地 CLI（仅管理员） -->
        <n-tab-pane name="local_cli">
          <template #tab>
            <span class="cli-tab-label">
              <Terminal :size="14" />
              服务端本地 CLI
              <n-tag size="tiny" :bordered="false" type="warning">仅管理员</n-tag>
            </span>
          </template>

          <div v-if="!isAdmin" class="ai-empty">
            <div class="ai-empty-icon warn"><ShieldAlert :size="26" /></div>
            <div class="ai-empty-title">仅管理员可管理服务端本地 CLI</div>
            <div class="ai-empty-desc">
              出于多租户安全边界考虑，本地 CLI 的路径扫描、默认模型切换与进程调用仅对 team admin 开放。普通成员仍可正常配置和使用 API 提供商。
            </div>
          </div>

          <div v-else class="cli-panel">
            <n-alert type="info" :show-icon="true" style="margin-bottom:14px">
              以只读非交互模式调用当前后端主机已安装的白名单 CLI（Codex / Claude / Antigravity / Gemini / Ollama），仅用于工作流编排对话与用例生成，绝不执行任意 shell 命令。
            </n-alert>

            <div class="cli-grid">
              <button
                v-for="cli in aiState.localClis"
                :key="cli.command"
                type="button"
                class="cli-card"
                :class="{
                  selected: selectedCliCmd === cli.command,
                  active: settings?.mode === 'local_cli' && settings?.local_command === cli.command,
                  disabled: !cli.installed
                }"
                @click="selectCliCard(cli)"
              >
                <div class="cli-card-hd">
                  <span style="display:inline-flex;align-items:center;gap:7px">
                    <AiBrandMark :brand="resolveBrandFromCommand(cli.command)" :name="cli.label" :size="16" />
                    <b>{{ cli.label }}</b>
                  </span>
                  <n-tag size="tiny" :bordered="false" :type="cli.installed ? 'success' : 'default'">
                    {{ settings?.mode === 'local_cli' && settings?.local_command === cli.command ? '当前使用' : (cli.installed ? '已安装' : '未检测到') }}
                  </n-tag>
                </div>
                <div class="cli-card-path kf-mono">{{ cli.path || `PATH 中未找到 ${cli.command}` }}</div>
                <div class="cli-card-sub">
                  <span v-if="cli.default_model">默认：{{ cli.default_model }}</span>
                  <span v-else-if="cli.installed">{{ cli.models.length ? `${cli.models.length} 个模型` : '点击上方刷新扫描模型' }}</span>
                </div>
              </button>
            </div>

            <div v-if="selectedCliOption" class="cli-detail">
              <div class="cli-detail-hd">
                <span>{{ selectedCliOption.label }} 配置</span>
                <n-button
                  type="primary"
                  size="small"
                  :disabled="!selectedCliOption.installed"
                  :loading="savingCli"
                  @click="activateLocalCli"
                >
                  设为当前使用并保存
                </n-button>
              </div>

              <div class="cli-field">
                <div class="cli-field-label">模型选择</div>
                <div class="cli-chips">
                  <button
                    type="button"
                    class="preset-chip"
                    :class="{ active: !cliModelInput.trim() }"
                    @click="cliModelInput = ''"
                  >
                    默认{{ selectedCliOption.default_model ? ` · ${selectedCliOption.default_model}` : '' }}
                  </button>
                  <button
                    v-for="m in selectedCliOption.models.filter(x => x.id !== selectedCliOption?.default_model)"
                    :key="m.id"
                    type="button"
                    class="preset-chip"
                    :class="{ active: cliModelInput === m.id }"
                    @click="cliModelInput = m.id"
                  >{{ m.label || m.id }}</button>
                </div>
                <div class="cli-input-hint">手动指定或覆盖模型 ID（留空则沿用 CLI 默认）</div>
                <n-input
                  v-model:value="cliModelInput"
                  size="small"
                  class="kf-mono"
                  placeholder="例如：claude-sonnet-4-5"
                  style="max-width:420px;margin-top:4px"
                />
              </div>

              <div v-if="selectedCliOption.supports_effort && selectedCliOption.effort_levels.length" class="cli-field">
                <div class="cli-field-label">推理强度 (Reasoning Effort)</div>
                <div class="cli-chips">
                  <button
                    type="button"
                    class="preset-chip"
                    :class="{ active: !cliEffort }"
                    @click="cliEffort = ''"
                  >默认{{ selectedCliOption.default_effort ? ` · ${selectedCliOption.default_effort}` : '' }}</button>
                  <button
                    v-for="lv in selectedCliOption.effort_levels"
                    :key="lv"
                    type="button"
                    class="preset-chip"
                    :class="{ active: cliEffort === lv }"
                    @click="cliEffort = lv"
                  >{{ lv }}</button>
                </div>
              </div>
            </div>
          </div>
        </n-tab-pane>
      </n-tabs>
    </div>

    <McpServerPanel v-else-if="centerTab === 'mcp'" @open-trace="openTraceFromMcp" />

    <CallTracesPanel
      v-else
      :initial-kind="traceKind"
      :initial-trace-id="traceId"
      @clear-trace="clearTraceQuery"
    />

    <!-- 新增/编辑 API 提供商弹窗 -->
    <n-modal v-model:show="showDialog" :mask-closable="!savingDraft" style="width:560px;max-width:94vw">
      <n-card
        :title="editingId ? '编辑 API 提供商' : '新增 API 提供商'"
        :bordered="false"
        closable
        @close="!savingDraft && (showDialog = false)"
      >
        <n-form label-placement="top" size="small">
          <n-form-item label="提供商类型">
            <div class="preset-row">
              <button
                v-for="preset in AI_PROVIDER_PRESETS"
                :key="preset.kind"
                type="button"
                class="preset-chip"
                :class="{ active: draft.kind === preset.kind }"
                :disabled="savingDraft"
                @click="applyPreset(preset)"
              >
                <AiBrandMark :brand="resolveBrandFromProvider(preset.kind, preset.label, preset.baseUrl, [])" :name="preset.label" :size="14" />
                {{ preset.label }}
              </button>
            </div>
          </n-form-item>

          <n-form-item label="名称">
            <n-input v-model:value="draft.name" :disabled="savingDraft" placeholder="如：DeepSeek / 内网网关" />
          </n-form-item>

          <n-form-item label="服务地址 (Base URL)">
            <n-input
              v-model:value="draft.base_url"
              :disabled="savingDraft"
              class="kf-mono"
              placeholder="https://api.openai.com 或 http://localhost:11434/v1"
            />
          </n-form-item>

          <n-form-item :label="draftKeyLabel">
            <div style="width:100%">
              <n-input
                v-model:value="draft.api_key"
                type="password"
                show-password-on="click"
                autocomplete="off"
                :disabled="savingDraft || draft.clear_api_key"
                :placeholder="draft.has_saved_key ? '留空保留已保存的密钥' : (draftIsLocal ? '本地服务可留空' : 'sk-...')"
              />
              <div v-if="editingId && draft.has_saved_key" class="key-clear-row">
                <n-checkbox v-model:checked="draft.clear_api_key" size="small">清除已保存的 API 密钥</n-checkbox>
              </div>
            </div>
          </n-form-item>

          <n-form-item label="默认模型">
            <div class="model-control-row">
              <n-select
                v-if="!modelManual && draft.models.length"
                v-model:value="draft.default_model"
                filterable
                tag
                :disabled="savingDraft"
                :options="modelSelectOptions"
                placeholder="选择或搜索模型"
                style="flex:1"
              />
              <n-input
                v-else
                v-model:value="draft.default_model"
                :disabled="savingDraft"
                class="kf-mono"
                placeholder="如：gpt-4o / deepseek-chat / qwen2.5-coder:7b"
                style="flex:1"
              />
              <n-button
                v-if="draft.models.length"
                size="small"
                quaternary
                :disabled="savingDraft"
                :title="modelManual ? '从列表选择' : '手动输入'"
                @click="modelManual = !modelManual"
              >
                <template #icon><Edit3 :size="14" /></template>
              </n-button>
              <n-button
                size="small"
                secondary
                :loading="probingKind === 'fetch'"
                :disabled="savingDraft || probingKind !== null"
                @click="probeDraft('fetch')"
              >
                <template #icon><RefreshCw :size="13.5" /></template>
                拉取模型
              </n-button>
            </div>
          </n-form-item>

          <n-form-item>
            <template #label>
              <div class="window-label-row">
                <span>上下文窗口 (tokens)</span>
                <span class="window-val kf-mono">{{ formatWindowCompact(draft.context_window) }}</span>
              </div>
            </template>
            <div class="window-control">
              <div class="window-slider-wrap">
                <n-slider
                  v-model:value="windowSliderIndex"
                  :min="0"
                  :max="AI_WINDOW_STOPS.length - 1"
                  :step="1"
                  :tooltip="false"
                  :disabled="savingDraft"
                />
                <div class="window-ticks">
                  <button
                    v-for="s in AI_WINDOW_STOPS"
                    :key="s.tokens"
                    type="button"
                    class="window-tick"
                    :class="{ active: draft.context_window === s.tokens }"
                    @click="draft.context_window = s.tokens"
                  >{{ s.label }}</button>
                </div>
              </div>
              <n-input-number
                v-model:value="draft.context_window"
                :min="4096"
                :max="2000000"
                :step="16000"
                :show-button="false"
                size="small"
                style="width:108px"
              />
            </div>
          </n-form-item>

          <div class="switch-list">
            <div class="switch-row">
              <span>设为当前默认提供商</span>
              <n-switch v-model:value="draft.set_active" size="small" />
            </div>
            <div class="switch-row">
              <span>支持多模态（图片输入标记）</span>
              <n-switch v-model:value="draft.multi_modal" size="small" />
            </div>
          </div>

          <div class="adv-box">
            <button type="button" class="adv-toggle" @click="advancedOpen = !advancedOpen">
              <ChevronDown v-if="advancedOpen" :size="14" />
              <ChevronRight v-else :size="14" />
              <span>高级选项（超时 / 自定义请求头）</span>
              <span class="kf-muted" style="margin-left:auto;font-weight:400">
                {{ draft.timeout_secs || 90 }}s · {{ draft.headers.length }} 个请求头
              </span>
            </button>
            <div v-if="advancedOpen" class="adv-body">
              <n-form-item label="请求超时（秒，1–600）">
                <n-input-number v-model:value="draft.timeout_secs" :min="1" :max="600" style="width:140px" />
              </n-form-item>
              <div class="headers-hd">
                <span>自定义请求头（值加密保存，禁止覆盖系统头）</span>
                <n-button size="tiny" dashed @click="draft.headers.push({ name: '', value: '', saved: false })">+ 添加请求头</n-button>
              </div>
              <div v-for="(hr, idx) in draft.headers" :key="idx" class="header-row">
                <n-input v-model:value="hr.name" size="small" class="kf-mono" placeholder="X-Custom-Header" />
                <n-input
                  v-model:value="hr.value"
                  type="password"
                  show-password-on="click"
                  size="small"
                  :placeholder="hr.saved ? '留空保留原值' : '请求头值'"
                />
                <n-button size="small" quaternary type="error" @click="draft.headers.splice(idx, 1)">
                  <template #icon><Trash2 :size="13" /></template>
                </n-button>
              </div>
            </div>
          </div>
        </n-form>

        <div v-if="probeFeedback" class="probe-feedback" :class="probeFeedback.ok ? 'ok' : 'err'">
          {{ probeFeedback.text }}
        </div>

        <template #footer>
          <div class="dialog-footer">
            <n-button
              size="small"
              secondary
              :loading="probingKind === 'test'"
              :disabled="savingDraft || probingKind !== null"
              @click="probeDraft('test')"
            >
              <template #icon><Activity :size="14" /></template>
              测试连接
            </n-button>
            <div class="kf-flex">
              <n-button size="small" :disabled="savingDraft" @click="showDialog = false">取消</n-button>
              <n-button size="small" type="primary" :loading="savingDraft" @click="saveDraft">
                {{ editingId ? '保存修改' : '添加' }}
              </n-button>
            </div>
          </div>
        </template>
      </n-card>
    </n-modal>
  </div>
</template>

<style scoped>
.ai-settings-page { display: flex; flex-direction: column; gap: 12px; }
.ai-page-hd { display: flex; align-items: flex-start; justify-content: space-between; gap: 16px; flex-wrap: wrap; }
.ai-page-hd-left { flex: 1; min-width: 280px; }
.ai-title-row { display: flex; align-items: center; gap: 10px; flex-wrap: wrap; }
.ai-title-icon { color: var(--kf-primary); }
.ai-title-row h1 { margin: 0; font-size: 20px; font-weight: 650; color: var(--kf-ink); }
.ai-active-pill { font-weight: 500; }
.ai-page-desc { margin: 6px 0 0; font-size: 13px; color: var(--kf-muted); line-height: 1.5; max-width: 780px; }

.ai-card { background: var(--kf-surface); border: 1px solid var(--kf-border); border-radius: var(--kf-radius); padding: 10px 18px 18px; }
.center-seg { display: inline-flex; align-self: flex-start; gap: 4px; padding: 3px; border-radius: 9px; background: var(--kf-surface-soft); border: 1px solid var(--kf-border); }
.center-seg-btn { display: inline-flex; align-items: center; gap: 6px; border: none; background: transparent; color: var(--kf-muted); font-size: 13px; font-weight: 500; padding: 6px 14px; border-radius: 6px; cursor: pointer; transition: all 0.14s; }
.center-seg-btn:hover { color: var(--kf-ink); }
.center-seg-btn.active { background: var(--kf-surface); color: var(--kf-ink); font-weight: 600; box-shadow: 0 1px 2px rgba(0, 0, 0, 0.12); }
.cli-input-hint { margin-top: 10px; font-size: 11.5px; color: var(--kf-muted); }
.cli-tab-label { display: inline-flex; align-items: center; gap: 6px; }

.ai-empty { padding: 48px 24px; text-align: center; display: flex; flex-direction: column; align-items: center; gap: 10px; }
.ai-empty-icon { width: 52px; height: 52px; border-radius: 14px; background: var(--kf-primary-soft); color: var(--kf-primary); display: flex; align-items: center; justify-content: center; }
.ai-empty-icon.warn { background: var(--kf-warn-bg); color: var(--kf-warn-ink); }
.ai-empty-title { font-size: 15px; font-weight: 600; color: var(--kf-ink); }
.ai-empty-desc { font-size: 12.5px; color: var(--kf-muted); max-width: 480px; line-height: 1.6; margin-bottom: 6px; }
.ai-empty-desc code { background: var(--kf-surface-soft); padding: 1px 6px; border-radius: 4px; font-size: 12px; }

.provider-list { display: flex; flex-direction: column; gap: 8px; padding-top: 4px; }
.provider-list-hd { display: flex; justify-content: space-between; font-size: 12px; font-weight: 600; color: var(--kf-muted); padding: 0 2px 4px; }
.provider-row { display: flex; align-items: center; justify-content: space-between; gap: 12px; padding: 10px 12px; border: 1px solid var(--kf-border); border-radius: var(--kf-radius-sm); background: var(--kf-surface); transition: border-color 0.15s, background 0.15s; flex-wrap: wrap; }
.provider-row:hover { border-color: var(--kf-border-strong); background: var(--kf-surface-soft); }
.provider-row.active { border-color: var(--kf-primary-border); background: var(--kf-primary-soft); }
.provider-row-main { flex: 1; min-width: 260px; display: flex; align-items: center; gap: 12px; cursor: pointer; }
.provider-mark { width: 28px; height: 28px; border-radius: 8px; color: #fff; font-weight: 700; font-size: 13px; display: inline-flex; align-items: center; justify-content: center; flex-shrink: 0; }
.provider-info { min-width: 140px; flex: 1; }
.provider-name { display: flex; align-items: center; gap: 6px; font-size: 13.5px; font-weight: 600; color: var(--kf-ink); }
.provider-url { font-size: 11.5px; color: var(--kf-muted); overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
.provider-model { font-size: 12px; color: var(--kf-ink-2); background: var(--kf-surface-soft); border: 1px solid var(--kf-border); padding: 2px 8px; border-radius: 5px; max-width: 240px; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
.provider-meta { font-size: 11.5px; white-space: nowrap; }
.provider-actions { display: flex; align-items: center; gap: 6px; }
.active-badge { display: inline-flex; align-items: center; gap: 4px; font-size: 12px; font-weight: 600; color: var(--kf-primary); padding: 4px 10px; border-radius: 6px; background: var(--kf-surface); border: 1px solid var(--kf-primary-border); }

.cli-panel { padding-top: 6px; }
.cli-grid { display: grid; grid-template-columns: repeat(auto-fill, minmax(220px, 1fr)); gap: 10px; margin-bottom: 16px; }
.cli-card { text-align: left; border: 1px solid var(--kf-border); background: var(--kf-surface); border-radius: var(--kf-radius-sm); padding: 12px; cursor: pointer; display: flex; flex-direction: column; gap: 6px; transition: border-color 0.15s, background 0.15s; }
.cli-card:hover { border-color: var(--kf-border-strong); }
.cli-card.selected { border-color: var(--kf-primary); box-shadow: 0 0 0 2px var(--kf-primary-soft); }
.cli-card.active { background: var(--kf-primary-soft); }
.cli-card.disabled { opacity: 0.6; }
.cli-card-hd { display: flex; align-items: center; justify-content: space-between; font-size: 13.5px; color: var(--kf-ink); }
.cli-card-path { font-size: 11px; color: var(--kf-muted); overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
.cli-card-sub { font-size: 11.5px; color: var(--kf-ink-2); }
.cli-detail { border: 1px solid var(--kf-border); border-radius: var(--kf-radius-sm); padding: 14px; background: var(--kf-surface-soft); display: flex; flex-direction: column; gap: 14px; }
.cli-detail-hd { display: flex; align-items: center; justify-content: space-between; font-size: 13.5px; font-weight: 600; color: var(--kf-ink); }
.cli-field-label { font-size: 12px; font-weight: 600; color: var(--kf-ink-2); margin-bottom: 6px; }
.cli-chips { display: flex; flex-wrap: wrap; gap: 6px; }

.preset-row { display: flex; flex-wrap: wrap; gap: 6px; }
.preset-chip { display: inline-flex; align-items: center; gap: 6px; border: 1px solid var(--kf-border); background: var(--kf-surface); color: var(--kf-ink-2); font-size: 12px; padding: 5px 10px; border-radius: 6px; cursor: pointer; transition: all 0.14s; }
.preset-chip:hover { border-color: var(--kf-border-strong); color: var(--kf-ink); }
.preset-chip.active { border-color: var(--kf-primary); background: var(--kf-primary-soft); color: var(--kf-primary); font-weight: 600; }
.preset-dot { width: 8px; height: 8px; border-radius: 50%; }

.model-control-row { display: flex; align-items: center; gap: 6px; width: 100%; }
.key-clear-row { margin-top: 6px; }
.window-label-row { display: flex; align-items: center; justify-content: space-between; width: 100%; gap: 8px; }
.window-val { font-size: 11.5px; color: var(--kf-primary); font-weight: 600; }
.window-control { display: flex; align-items: center; gap: 12px; width: 100%; }
.window-slider-wrap { flex: 1; display: flex; flex-direction: column; gap: 2px; }
.window-ticks { display: flex; justify-content: space-between; }
.window-tick { border: none; background: transparent; font-size: 10.5px; color: var(--kf-muted); cursor: pointer; padding: 0 2px; }
.window-tick.active { color: var(--kf-primary); font-weight: 600; }

.switch-list { display: flex; flex-direction: column; gap: 8px; margin-bottom: 12px; }
.switch-row { display: flex; align-items: center; justify-content: space-between; font-size: 12.5px; color: var(--kf-ink-2); }

.adv-box { border: 1px solid var(--kf-border); border-radius: var(--kf-radius-sm); overflow: hidden; background: var(--kf-surface-soft); }
.adv-toggle { width: 100%; border: none; background: transparent; display: flex; align-items: center; gap: 6px; padding: 8px 10px; font-size: 12px; font-weight: 600; color: var(--kf-ink-2); cursor: pointer; }
.adv-body { padding: 10px; border-top: 1px solid var(--kf-border); background: var(--kf-surface); display: flex; flex-direction: column; gap: 8px; }
.headers-hd { display: flex; align-items: center; justify-content: space-between; font-size: 11.5px; color: var(--kf-muted); }
.header-row { display: grid; grid-template-columns: 1fr 1fr auto; gap: 6px; align-items: center; }

.probe-feedback { margin-top: 12px; padding: 8px 10px; border-radius: 6px; font-size: 12px; line-height: 1.4; }
.probe-feedback.ok { background: var(--kf-success-bg); border: 1px solid var(--kf-success-border); color: var(--kf-success-ink); }
.probe-feedback.err { background: var(--kf-danger-bg); border: 1px solid var(--kf-danger-border); color: var(--kf-danger-ink); }

.dialog-footer { display: flex; align-items: center; justify-content: space-between; gap: 10px; }
</style>
