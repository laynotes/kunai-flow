<script setup lang="ts">
import { computed, onMounted, onUnmounted, ref } from 'vue'
import { useMessage } from 'naive-ui'
import { Brain, Check, ChevronDown, RefreshCw, Search, Settings, X } from 'lucide-vue-next'
import { api, errMsg } from '@/api'
import {
  aiState,
  clampEffortLevel,
  effortShortLabel,
  loadAiSettings,
  loadLocalClis,
  resolveBrandFromCommand,
  resolveBrandFromProvider,
  resolveEffectiveAiSelection,
  setMemberAiPref,
  type BrandKind,
} from '@/ai'
import AiBrandMark from './AiBrandMark.vue'

interface PickerModel {
  id: string
  label: string
  effortLevels: string[] | null
}

interface PickerProvider {
  key: string
  name: string
  brand: BrandKind
  isLocal: boolean
  providerId: string | null
  localCommand: string | null
  defaultModel: string | null
  defaultEffort: string | null
  models: PickerModel[]
  effortLevels: string[]
  selectedModel: string
  active: boolean
  supportsEffort: boolean
  isEnvFallback?: boolean
}

const emit = defineEmits<{
  (e: 'changed'): void
}>()

const message = useMessage()
const open = ref(false)
const search = ref('')
const selectedKey = ref<string | null>(null)
const switching = ref(false)
const refreshingApi = ref(false)
const fetchError = ref('')

const settings = computed(() => aiState.settings)
const isAdmin = computed(() => !!settings.value?.is_admin)
const effectiveSel = computed(() => resolveEffectiveAiSelection())

const pickerProviders = computed<PickerProvider[]>(() => {
  const s = settings.value
  const eff = effectiveSel.value
  const list: PickerProvider[] = []
  if (!s || !eff) return list

  const usingCli = isAdmin.value && eff.mode === 'local_cli'
  const localModel = (eff.local_model || '').trim()

  if (isAdmin.value) {
    for (const opt of aiState.localClis) {
      if (!opt.installed) continue
      const active = usingCli && eff.local_command === opt.command
      const models: PickerModel[] = opt.models.map(m => ({
        id: m.id,
        label: m.label || m.id,
        effortLevels: m.effort_levels || null,
      }))
      if (active && localModel && !models.some(m => m.id === localModel)) {
        models.unshift({ id: localModel, label: localModel, effortLevels: null })
      }
      const effortLevels = opt.supports_effort && !opt.effort_levels.length
        ? ['low', 'medium', 'high']
        : (opt.effort_levels || [])
      list.push({
        key: `local:${opt.command}`,
        name: opt.label,
        brand: resolveBrandFromCommand(opt.command),
        isLocal: true,
        providerId: null,
        localCommand: opt.command,
        defaultModel: opt.default_model || null,
        defaultEffort: opt.default_effort || null,
        models,
        effortLevels,
        selectedModel: active ? localModel : '',
        active,
        supportsEffort: opt.supports_effort,
      })
    }
  }

  for (const p of s.providers) {
    const active = !usingCli && eff.provider_id === p.id
    const rawModels = [...(p.models || [])]
    if (p.default_model && !rawModels.includes(p.default_model)) rawModels.unshift(p.default_model)
    if (active && eff.model && !rawModels.includes(eff.model)) rawModels.unshift(eff.model)
    const activeModel = active ? (eff.model || p.default_model || rawModels[0] || '') : ''
    list.push({
      key: `api:${p.id}`,
      name: p.name,
      brand: resolveBrandFromProvider(p.kind, p.name, p.base_url, rawModels),
      isLocal: false,
      providerId: p.id,
      localCommand: null,
      defaultModel: p.default_model || null,
      defaultEffort: null,
      models: rawModels.map(id => ({ id, label: id, effortLevels: null })),
      effortLevels: ['low', 'medium', 'high'],
      selectedModel: activeModel,
      active,
      supportsEffort: true,
    })
  }

  if (!s.providers.length && s.env_fallback?.configured) {
    const m = s.env_fallback.model || ''
    list.push({
      key: 'env:kunaiproxy',
      name: 'KunAIProxy (默认)',
      brand: 'custom',
      isLocal: false,
      providerId: null,
      localCommand: null,
      defaultModel: m || null,
      defaultEffort: null,
      models: m ? [{ id: m, label: m, effortLevels: null }] : [],
      effortLevels: ['low', 'medium', 'high'],
      selectedModel: !usingCli ? m : '',
      active: !usingCli,
      supportsEffort: true,
      isEnvFallback: true,
    })
  }

  return list
})

const localProviders = computed(() => pickerProviders.value.filter(p => p.isLocal))
const apiProviders = computed(() => pickerProviders.value.filter(p => !p.isLocal))
const showGroupLabels = computed(() => localProviders.value.length > 0 && apiProviders.value.length > 0)

const activeProvider = computed<PickerProvider | null>(
  () => pickerProviders.value.find(p => p.active) || pickerProviders.value[0] || null
)

const selectedProvider = computed<PickerProvider | null>(() => {
  if (selectedKey.value) {
    const found = pickerProviders.value.find(p => p.key === selectedKey.value)
    if (found) return found
  }
  return activeProvider.value
})

function effectiveEffortLevels(p: PickerProvider | null): string[] {
  if (!p || !p.supportsEffort) return []
  const effModel = (p.active && p.selectedModel.trim()) || (p.defaultModel || '').trim()
  if (effModel) {
    const m = p.models.find(x => x.id === effModel)
    if (m?.effortLevels) return m.effortLevels
  }
  if (p.localCommand === 'agy' && !effModel) return []
  return p.effortLevels
}

const currentEffort = computed(() => (effectiveSel.value?.reasoning_effort || '').trim().toLowerCase())
const selectedEffortLevels = computed(() => effectiveEffortLevels(selectedProvider.value))
const effortEnabled = computed(() => selectedEffortLevels.value.length > 0)
const displayedEffort = computed(() => clampEffortLevel(currentEffort.value, selectedEffortLevels.value))

const currentEffortText = computed(() => {
  if (displayedEffort.value) return effortShortLabel(displayedEffort.value)
  const def = selectedProvider.value?.defaultEffort
  if (def) return `默认 (${effortShortLabel(def)})`
  return '默认'
})

const effortSegments = computed(() => [
  { level: '', label: '默认' },
  ...selectedEffortLevels.value.map(lv => ({ level: lv, label: effortShortLabel(lv) })),
])

const triggerInfo = computed(() => {
  const s = settings.value
  const active = activeProvider.value
  if (!s || !active) {
    return { label: '未配置模型', brand: 'custom' as BrandKind, name: 'AI', effortBadge: '', tooltip: '点击配置或切换 AI 模型', warn: true }
  }
  let label = ''
  if (active.isLocal) {
    const m = (s.local_model || '').trim()
    if (m) {
      const hit = active.models.find(x => x.id === m)
      label = hit?.label || m
    } else if (active.defaultModel) {
      const hit = active.models.find(x => x.id === active.defaultModel)
      label = hit?.label || active.defaultModel
    } else {
      label = active.name
    }
  } else {
    label = active.selectedModel || active.defaultModel || (active.isEnvFallback ? 'KunAIProxy (默认)' : active.name)
  }
  const activeLevels = effectiveEffortLevels(active)
  const eff = activeLevels.length ? clampEffortLevel(currentEffort.value, activeLevels) : ''
  const effortBadge = eff ? effortShortLabel(eff) : ''
  const tooltip = active.isLocal
    ? `${active.name} · ${label}`
    : `${active.name} · ${label}`
  return { label, brand: active.brand, name: active.name, effortBadge, tooltip, warn: false }
})

const searchResults = computed(() => {
  const q = search.value.trim().toLowerCase()
  if (!q) return []
  const out: Array<{ provider: PickerProvider; models: PickerModel[] }> = []
  for (const p of pickerProviders.value) {
    const pMatch = p.name.toLowerCase().includes(q)
    const models = p.models.filter(
      m => pMatch || m.id.toLowerCase().includes(q) || m.label.toLowerCase().includes(q)
    )
    if (models.length) out.push({ provider: p, models })
  }
  return out
})

const isRefreshing = computed(() =>
  refreshingApi.value || (selectedProvider.value?.isLocal && aiState.cliLoading)
)

function defaultCliDisplay(p: PickerProvider): { label: string; badge: string | null } {
  if (!p.defaultModel) return { label: '默认模型（沿用 CLI 配置）', badge: null }
  const hit = p.models.find(m => m.id === p.defaultModel)
  return { label: '沿用 CLI 默认', badge: hit?.label || p.defaultModel }
}

function selectRailProvider(p: PickerProvider) {
  search.value = ''
  selectedKey.value = p.key
}

function onOpenChange(val: boolean) {
  open.value = val
  fetchError.value = ''
  if (!val) {
    search.value = ''
    return
  }
  search.value = ''
  selectedKey.value = activeProvider.value?.key || null
  if (isAdmin.value && !aiState.cliEnriched) {
    loadLocalClis(true).catch(() => { /* ignore */ })
  }
}

async function selectModel(p: PickerProvider, modelId: string) {
  if (switching.value || p.isEnvFallback) return
  if (!isAdmin.value) {
    if (p.providerId) {
      setMemberAiPref({ provider_id: p.providerId, model: modelId })
      message.success('已切换为个人会话模型')
      open.value = false
      emit('changed')
    }
    return
  }
  switching.value = true
  try {
    if (p.isLocal && p.localCommand) {
      await api.put('/ai/settings', {
        mode: 'local_cli',
        local_command: p.localCommand,
        local_model: modelId,
        reasoning_effort: settings.value?.local_command === p.localCommand ? settings.value.reasoning_effort : '',
      })
    } else if (p.providerId) {
      await api.put('/ai/settings', {
        mode: 'api',
        active_provider_id: p.providerId,
        active_model: modelId,
      })
    }
    await loadAiSettings()
    open.value = false
    emit('changed')
  } catch (e) {
    message.error(errMsg(e))
  } finally {
    switching.value = false
  }
}

async function selectEffort(level: string) {
  if (switching.value) return
  if (!isAdmin.value) {
    setMemberAiPref({ reasoning_effort: level })
    message.success('已更新个人推理强度偏好')
    emit('changed')
    return
  }
  switching.value = true
  try {
    await api.put('/ai/settings', { reasoning_effort: level })
    await loadAiSettings()
    emit('changed')
  } catch (e) {
    message.error(errMsg(e))
  } finally {
    switching.value = false
  }
}

async function refreshModels() {
  fetchError.value = ''
  const cur = selectedProvider.value
  if (cur && !cur.isLocal && cur.providerId) {
    refreshingApi.value = true
    try {
      const res = await api.post('/ai/providers/probe', {
        provider_id: cur.providerId,
        persist_models: true,
      })
      await loadAiSettings()
      message.success(`已刷新 ${res?.count ?? 0} 个模型`)
    } catch (e) {
      fetchError.value = errMsg(e)
    } finally {
      refreshingApi.value = false
    }
    return
  }
  if (isAdmin.value) {
    await loadLocalClis(true)
  } else {
    await loadAiSettings()
  }
}

function openSettingsPage() {
  open.value = false
  window.open('#/ai-settings', '_blank')
}

function onWindowFocus() {
  if (localStorage.getItem('kf_token')) {
    loadAiSettings().then(() => {
      if (isAdmin.value && !aiState.cliEnriched) loadLocalClis(false)
    }).catch(() => { /* ignore */ })
  }
}

onMounted(async () => {
  await loadAiSettings().catch(() => { /* ignore */ })
  if (isAdmin.value) loadLocalClis(false).catch(() => { /* ignore */ })
  window.addEventListener('focus', onWindowFocus)
})
onUnmounted(() => {
  window.removeEventListener('focus', onWindowFocus)
})
</script>

<template>
  <n-popover
    :show="open"
    trigger="click"
    placement="top-end"
    :show-arrow="false"
    raw
    style="padding:0"
    @update:show="onOpenChange"
  >
    <template #trigger>
      <button
        type="button"
        class="mp-trigger"
        :class="{ warn: triggerInfo.warn }"
        :title="triggerInfo.tooltip"
      >
        <AiBrandMark :brand="triggerInfo.brand" :name="triggerInfo.name" :size="triggerInfo.brand === 'custom' ? 16 : 14" />
        <span class="mp-trigger-label">{{ triggerInfo.label }}</span>
        <span v-if="triggerInfo.effortBadge" class="mp-trigger-effort">{{ triggerInfo.effortBadge }}</span>
        <ChevronDown :size="12" class="mp-trigger-caret" />
      </button>
    </template>

    <div class="mp-panel">
      <!-- 顶部搜索 + 刷新 + 设置 -->
      <div class="mp-top">
        <div class="mp-search-box">
          <Search :size="13" class="mp-search-ico" />
          <input
            v-model="search"
            type="text"
            class="mp-search-input"
            placeholder="搜索模型或提供商..."
          />
          <button v-if="search" type="button" class="mp-clear-btn" title="清除搜索" @click="search = ''">
            <X :size="12" />
          </button>
        </div>
        <button
          type="button"
          class="mp-top-btn"
          :disabled="isRefreshing || switching"
          title="刷新模型"
          @click="refreshModels"
        >
          <RefreshCw :size="14" :class="{ spin: isRefreshing }" />
        </button>
        <button
          type="button"
          class="mp-top-btn"
          title="打开 AI 模型配置"
          @click="openSettingsPage"
        >
          <Settings :size="14" />
        </button>
      </div>

      <div v-if="fetchError" class="mp-fetch-err">{{ fetchError }}</div>

      <!-- 双栏主体：左侧提供商图标轨 + 右侧模型列表 -->
      <div class="mp-body">
        <div class="mp-rail">
          <span v-if="showGroupLabels" class="mp-rail-group">CLI</span>
          <div
            v-for="p in localProviders"
            :key="p.key"
            class="mp-rail-slot"
          >
            <span v-if="selectedProvider?.key === p.key" class="mp-rail-bar"></span>
            <button
              type="button"
              class="mp-rail-btn"
              :class="{ selected: selectedProvider?.key === p.key }"
              :title="`${p.name} · 本地 CLI`"
              @click="selectRailProvider(p)"
            >
              <AiBrandMark :brand="p.brand" :name="p.name" :size="p.brand === 'custom' ? 20 : 18" />
              <span v-if="p.active" class="mp-rail-dot"></span>
            </button>
          </div>

          <div v-if="showGroupLabels" class="mp-rail-sep"></div>
          <span v-if="showGroupLabels" class="mp-rail-group">API</span>

          <div
            v-for="p in apiProviders"
            :key="p.key"
            class="mp-rail-slot"
          >
            <span v-if="selectedProvider?.key === p.key" class="mp-rail-bar"></span>
            <button
              type="button"
              class="mp-rail-btn"
              :class="{ selected: selectedProvider?.key === p.key }"
              :title="`${p.name} · API`"
              @click="selectRailProvider(p)"
            >
              <AiBrandMark :brand="p.brand" :name="p.name" :size="p.brand === 'custom' ? 20 : 18" />
              <span v-if="p.active" class="mp-rail-dot"></span>
            </button>
          </div>
        </div>

        <div class="mp-main">
          <!-- 无搜索关键词：展示选中提供商的模型列表 -->
          <template v-if="!search.trim()">
            <template v-if="selectedProvider">
              <div class="mp-main-hd">
                <div class="mp-main-hd-left">
                  <AiBrandMark :brand="selectedProvider.brand" :name="selectedProvider.name" :size="selectedProvider.brand === 'custom' ? 16 : 14" />
                  <span class="mp-main-name">{{ selectedProvider.name }}</span>
                  <span class="mp-main-tag">{{ selectedProvider.isLocal ? 'CLI' : 'API' }}</span>
                </div>
                <span class="mp-main-count">{{ selectedProvider.models.length }} 个模型</span>
              </div>

              <div class="mp-list">
                <template v-if="selectedProvider.isLocal">
                  <button
                    type="button"
                    class="mp-row"
                    :class="{ active: selectedProvider.active && !selectedProvider.selectedModel }"
                    :disabled="switching"
                    @click="selectModel(selectedProvider, '')"
                  >
                    <span class="mp-row-label">{{ defaultCliDisplay(selectedProvider).label }}</span>
                    <span v-if="defaultCliDisplay(selectedProvider).badge" class="mp-row-badge">
                      {{ defaultCliDisplay(selectedProvider).badge }}
                    </span>
                    <Check v-if="selectedProvider.active && !selectedProvider.selectedModel" :size="14" class="mp-row-check" />
                  </button>
                  <div v-if="selectedProvider.models.length" class="mp-list-sep"></div>
                  <div v-else class="mp-empty-inline">
                    <div>该 CLI 使用默认模型</div>
                    <div>点击右上角刷新可尝试重新扫描</div>
                  </div>
                </template>

                <button
                  v-for="m in selectedProvider.models"
                  :key="selectedProvider.key + ':' + m.id"
                  type="button"
                  class="mp-row"
                  :class="{ active: selectedProvider.active && selectedProvider.selectedModel === m.id }"
                  :disabled="switching"
                  @click="selectModel(selectedProvider, m.id)"
                >
                  <span class="mp-row-label">{{ m.label }}</span>
                  <span v-if="selectedProvider.defaultModel === m.id && !selectedProvider.isLocal" class="mp-row-badge">默认</span>
                  <Check v-if="selectedProvider.active && selectedProvider.selectedModel === m.id" :size="14" class="mp-row-check" />
                </button>

                <div v-if="!selectedProvider.models.length && !selectedProvider.isLocal" class="mp-empty">
                  <div class="mp-empty-title">暂无可用模型</div>
                  <div class="mp-empty-sub">
                    {{ selectedProvider.isEnvFallback ? '点击右上角齿轮添加提供商或设置模型' : '点击右上角刷新按钮拉取模型列表' }}
                  </div>
                </div>
              </div>
            </template>
            <div v-else class="mp-empty">
              <div class="mp-empty-title">暂无可用模型</div>
              <div class="mp-empty-sub">请点击右上角齿轮前往「AI 模型配置」添加提供商</div>
            </div>
          </template>

          <!-- 搜索结果 -->
          <template v-else>
            <div class="mp-main-hd">
              <span class="mp-main-search-title">搜索结果</span>
            </div>
            <div class="mp-list">
              <div v-if="!searchResults.length" class="mp-empty">
                <div class="mp-empty-title">没有匹配的模型</div>
              </div>
              <template v-for="grp in searchResults" :key="grp.provider.key">
                <div class="mp-search-grp-hd">
                  <AiBrandMark :brand="grp.provider.brand" :name="grp.provider.name" :size="grp.provider.brand === 'custom' ? 14 : 12" />
                  <span>{{ grp.provider.name }}</span>
                </div>
                <button
                  v-for="m in grp.models"
                  :key="grp.provider.key + ':' + m.id"
                  type="button"
                  class="mp-row"
                  :class="{ active: grp.provider.active && grp.provider.selectedModel === m.id }"
                  :disabled="switching"
                  @click="selectModel(grp.provider, m.id)"
                >
                  <span class="mp-row-label">{{ m.label }}</span>
                  <span v-if="grp.provider.defaultModel === m.id" class="mp-row-badge">默认</span>
                  <Check v-if="grp.provider.active && grp.provider.selectedModel === m.id" :size="14" class="mp-row-check" />
                </button>
              </template>
            </div>
          </template>
        </div>
      </div>

      <!-- 底部推理强度分段控制 -->
      <div class="mp-effort">
        <div class="mp-effort-hd">
          <span class="mp-effort-title">
            <Brain :size="13" />
            推理强度
          </span>
          <span class="mp-effort-val">{{ effortEnabled ? currentEffortText : '当前不支持' }}</span>
        </div>
        <div v-if="effortEnabled" class="mp-effort-seg">
          <button
            v-for="seg in effortSegments"
            :key="seg.level || 'default'"
            type="button"
            class="mp-seg-btn"
            :class="{ active: displayedEffort === seg.level }"
            :disabled="switching"
            @click="selectEffort(seg.level)"
          >{{ seg.label }}</button>
        </div>
      </div>
    </div>
  </n-popover>
</template>

<style scoped>
.mp-trigger {
  display: inline-flex;
  align-items: center;
  gap: 5px;
  max-width: 196px;
  min-width: 0;
  height: 28px;
  padding: 0 7px;
  border: 1px solid transparent;
  border-radius: 8px;
  background: transparent;
  color: var(--kf-ink-2);
  font-size: 12px;
  font-weight: 500;
  cursor: pointer;
  transition: background-color 0.14s, border-color 0.14s, color 0.14s;
}
.mp-trigger:hover { background: var(--kf-surface-hover); color: var(--kf-ink); }
.mp-trigger.warn { background: var(--kf-warn-bg); border-color: var(--kf-warn-border); color: var(--kf-warn-ink); }
.mp-trigger-label { overflow: hidden; text-overflow: ellipsis; white-space: nowrap; min-width: 0; }
.mp-trigger-effort { flex-shrink: 0; font-size: 11px; color: var(--kf-muted); }
.mp-trigger-caret { flex-shrink: 0; opacity: 0.65; }

.mp-panel {
  width: 392px;
  max-width: calc(100vw - 24px);
  display: flex;
  flex-direction: column;
  overflow: hidden;
  border-radius: 10px;
  background: var(--kf-elevated);
  border: 1px solid var(--kf-border-strong);
  box-shadow: var(--kf-shadow-overlay);
  color: var(--kf-ink);
}

.mp-top {
  display: flex;
  align-items: center;
  gap: 6px;
  padding: 8px;
  border-bottom: 1px solid var(--kf-border);
}
.mp-search-box {
  flex: 1;
  min-width: 0;
  height: 30px;
  display: flex;
  align-items: center;
  gap: 5px;
  padding: 0 7px;
  border-radius: 6px;
  border: 1px solid var(--kf-border);
  background: var(--kf-surface-soft);
}
.mp-search-box:focus-within { border-color: var(--kf-primary); background: var(--kf-surface); }
.mp-search-ico { color: var(--kf-muted); flex-shrink: 0; }
.mp-search-input {
  flex: 1;
  min-width: 0;
  border: none;
  outline: none;
  background: transparent;
  color: var(--kf-ink);
  font-size: 12px;
  font-weight: 500;
}
.mp-clear-btn {
  border: none;
  background: transparent;
  color: var(--kf-muted);
  cursor: pointer;
  width: 18px;
  height: 18px;
  display: inline-flex;
  align-items: center;
  justify-content: center;
  border-radius: 4px;
}
.mp-clear-btn:hover { background: var(--kf-surface-hover); color: var(--kf-ink); }
.mp-top-btn {
  width: 30px;
  height: 30px;
  border: none;
  border-radius: 6px;
  background: transparent;
  color: var(--kf-muted);
  display: inline-flex;
  align-items: center;
  justify-content: center;
  cursor: pointer;
  flex-shrink: 0;
}
.mp-top-btn:hover:not(:disabled) { background: var(--kf-surface-soft); color: var(--kf-ink); }
.mp-top-btn:disabled { opacity: 0.45; cursor: not-allowed; }

.mp-fetch-err {
  padding: 5px 12px;
  font-size: 11.5px;
  color: var(--kf-danger-ink);
  background: var(--kf-danger-bg);
  border-bottom: 1px solid var(--kf-danger-border);
}

.mp-body {
  display: flex;
  height: 280px;
  min-height: 0;
}

.mp-rail {
  width: 52px;
  flex-shrink: 0;
  height: 100%;
  overflow-y: auto;
  display: flex;
  flex-direction: column;
  align-items: center;
  gap: 4px;
  padding: 8px 0;
  background: var(--kf-surface-soft);
  border-right: 1px solid var(--kf-border);
}
.mp-rail-group {
  font-size: 9px;
  font-weight: 700;
  letter-spacing: 0.04em;
  color: var(--kf-muted);
  user-select: none;
}
.mp-rail-sep {
  width: 24px;
  height: 1px;
  background: var(--kf-border);
  margin: 2px 0;
  flex-shrink: 0;
}
.mp-rail-slot {
  position: relative;
  width: 100%;
  display: flex;
  justify-content: center;
  flex-shrink: 0;
}
.mp-rail-bar {
  position: absolute;
  left: 0;
  top: 9px;
  width: 3px;
  height: 18px;
  border-radius: 0 99px 99px 0;
  background: var(--kf-primary);
}
.mp-rail-btn {
  position: relative;
  width: 36px;
  height: 36px;
  border-radius: 8px;
  border: 1px solid transparent;
  background: transparent;
  color: var(--kf-ink-2);
  display: inline-flex;
  align-items: center;
  justify-content: center;
  cursor: pointer;
  transition: background-color 0.14s, border-color 0.14s;
}
.mp-rail-btn:hover { background: var(--kf-surface-hover); color: var(--kf-ink); }
.mp-rail-btn.selected {
  background: var(--kf-surface);
  border-color: var(--kf-border-strong);
  color: var(--kf-ink);
}
.mp-rail-dot {
  position: absolute;
  top: 3px;
  right: 3px;
  width: 7px;
  height: 7px;
  border-radius: 50%;
  background: var(--kf-primary);
  border: 1.5px solid var(--kf-surface-soft);
}
.mp-rail-btn.selected .mp-rail-dot { border-color: var(--kf-surface); }

.mp-main {
  flex: 1;
  min-width: 0;
  min-height: 0;
  display: flex;
  flex-direction: column;
}
.mp-main-hd {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 8px;
  padding: 8px 10px 4px;
  flex-shrink: 0;
}
.mp-main-hd-left {
  display: flex;
  align-items: center;
  gap: 6px;
  min-width: 0;
}
.mp-main-name {
  font-size: 12.5px;
  font-weight: 650;
  color: var(--kf-ink);
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}
.mp-main-tag {
  flex-shrink: 0;
  padding: 0 5px;
  height: 17px;
  line-height: 17px;
  border-radius: 4px;
  border: 1px solid var(--kf-border);
  background: var(--kf-surface-soft);
  font-size: 10px;
  color: var(--kf-muted);
}
.mp-main-count {
  flex-shrink: 0;
  font-size: 11px;
  color: var(--kf-muted);
}
.mp-main-search-title {
  font-size: 11.5px;
  font-weight: 600;
  color: var(--kf-muted);
}

.mp-list {
  flex: 1;
  min-height: 0;
  overflow-y: auto;
  padding: 4px 6px 6px;
  display: flex;
  flex-direction: column;
  gap: 2px;
}
.mp-list-sep {
  height: 1px;
  background: var(--kf-border);
  margin: 3px 6px;
  flex-shrink: 0;
}
.mp-search-grp-hd {
  display: flex;
  align-items: center;
  gap: 5px;
  padding: 6px 8px 2px;
  font-size: 11px;
  font-weight: 600;
  color: var(--kf-muted);
}
.mp-row {
  width: 100%;
  min-height: 30px;
  padding: 0 8px;
  border: none;
  border-radius: 6px;
  background: transparent;
  color: var(--kf-ink-2);
  font-size: 12px;
  font-weight: 500;
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 6px;
  cursor: pointer;
  text-align: left;
  flex-shrink: 0;
  transition: background-color 0.12s, color 0.12s;
}
.mp-row:hover:not(:disabled) { background: var(--kf-surface-soft); color: var(--kf-ink); }
.mp-row.active { background: var(--kf-primary-soft); color: var(--kf-primary); font-weight: 600; }
.mp-row-label { flex: 1; min-width: 0; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
.mp-row-badge {
  flex-shrink: 0;
  max-width: 120px;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
  padding: 1px 5px;
  border-radius: 4px;
  font-size: 10px;
  background: var(--kf-surface-soft);
  border: 1px solid var(--kf-border);
  color: var(--kf-muted);
}
.mp-row.active .mp-row-badge {
  background: var(--kf-surface);
  border-color: var(--kf-primary-border);
  color: var(--kf-primary);
}
.mp-row-check { flex-shrink: 0; }

.mp-empty-inline {
  padding: 12px 10px;
  font-size: 11.5px;
  color: var(--kf-muted);
  line-height: 1.6;
}
.mp-empty {
  padding: 36px 14px;
  text-align: center;
  display: flex;
  flex-direction: column;
  gap: 4px;
}
.mp-empty-title { font-size: 12.5px; font-weight: 600; color: var(--kf-ink-2); }
.mp-empty-sub { font-size: 11px; color: var(--kf-muted); line-height: 1.5; }

.mp-effort {
  min-height: 64px;
  display: flex;
  flex-direction: column;
  justify-content: center;
  gap: 6px;
  padding: 8px 12px;
  border-top: 1px solid var(--kf-border);
}
.mp-effort-hd {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 8px;
}
.mp-effort-title {
  display: inline-flex;
  align-items: center;
  gap: 5px;
  font-size: 12px;
  color: var(--kf-muted);
}
.mp-effort-val { font-size: 11px; color: var(--kf-muted); }
.mp-effort-seg {
  display: flex;
  align-items: center;
  gap: 2px;
  padding: 2px;
  border-radius: 6px;
  background: var(--kf-surface-soft);
  border: 1px solid var(--kf-border);
}
.mp-seg-btn {
  flex: 1;
  min-width: 0;
  height: 24px;
  padding: 0 4px;
  border: none;
  border-radius: 4px;
  background: transparent;
  color: var(--kf-muted);
  font-size: 11px;
  font-weight: 500;
  cursor: pointer;
  transition: all 0.14s;
}
.mp-seg-btn:hover:not(:disabled) { color: var(--kf-ink); }
.mp-seg-btn.active {
  background: var(--kf-primary-soft);
  color: var(--kf-primary);
  font-weight: 600;
}

.spin { animation: mp-spin 0.9s linear infinite; }
@keyframes mp-spin { from { transform: rotate(0deg); } to { transform: rotate(360deg); } }
</style>
