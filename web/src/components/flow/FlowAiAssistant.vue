<script setup lang="ts">
import { computed, nextTick, onMounted, onUnmounted, ref, watch } from 'vue'
import { useRouter } from 'vue-router'
import { useDialog, useMessage } from 'naive-ui'
import {
  Activity,
  AlertTriangle,
  ArrowUp,
  Check,
  CheckCircle2,
  ChevronDown,
  ChevronRight,
  Copy,
  Edit3,
  History,
  Play,
  Plus,
  RefreshCw,
  Reply,
  RotateCw,
  Sparkles,
  Square,
  Trash2,
  Undo2,
  Wand2,
  Wrench,
  X,
} from 'lucide-vue-next'
import { api, errMsg } from '@/api'
import { confirmDialog } from '@/confirm'
import { toLocal } from '@/time'
import {
  composeQuotedPrompt,
  renderSafeMarkdown,
  resolveEffectiveAiSelection,
  splitQuotedPrompt,
  streamWorkflowChat,
  type AiChatMessage,
  type AiChatSession,
} from '@/ai'
import AiModelPicker from '../ai/AiModelPicker.vue'
import AiContextRing from '../ai/AiContextRing.vue'
import KfContextMenu, { type CtxItem } from '../common/KfContextMenu.vue'

const props = withDefaults(defineProps<{
  pipelineId: string | null
  projectId: string
  projectName: string
  workflowName: string
  isReadOnly: boolean
  visible?: boolean
  getLiveYaml: () => Promise<string>
}>(), {
  visible: true,
})

const emit = defineEmits<{
  (e: 'close'): void
  (e: 'apply-yaml', yaml: string): void
  (e: 'undo'): void
  (e: 'save-and-run'): void
}>()

const router = useRouter()
const message = useMessage()
const dialog = useDialog()
const recheckingId = ref<string | null>(null)

const STARTER_PROMPTS = [
  '从零生成一个包含构建、测试和健康检查的工作流',
  '在当前工作流部署前增加人工审批门禁和失败重试',
  '把当前工作流改为多分支并行（build → test/deploy）拓扑',
  '排查当前工作流配置的潜在问题并给出优化后的 YAML',
]

const KIND_COLOR: Record<string, string> = {
  shell: 'var(--kf-node-build)',
  upload: 'var(--kf-node-build)',
  run_tests: 'var(--kf-node-test)',
  ai_api_test: 'var(--kf-node-test)',
  ui_test: 'var(--kf-node-test)',
  deploy: 'var(--kf-node-deploy)',
  health_check: 'var(--kf-node-deploy)',
  remote_action: 'var(--kf-node-deploy)',
  approval: 'var(--kf-node-gate)',
}

const messages = ref<AiChatMessage[]>([])
const draftInput = ref('')
const draftQuotes = ref<string[]>([])
const textareaRef = ref<HTMLTextAreaElement | null>(null)
const includeContext = ref(true)
const liveYamlLen = ref(0)
const streaming = ref(false)
const ctxMenu = ref<{
  show: boolean
  x: number
  y: number
  selected: string
  msgIdx: number | null
  items: CtxItem[]
}>({
  show: false,
  x: 0,
  y: 0,
  selected: '',
  msgIdx: null,
  items: [],
})

const activeContextInfo = computed(() => {
  const eff = resolveEffectiveAiSelection()
  if (!eff) return { model: '', window: 128_000 }
  if (eff.mode === 'local_cli' && eff.local_command) {
    return { model: eff.local_model || `${eff.local_command} (默认)`, window: 200_000 }
  }
  if (eff.provider) {
    return {
      model: eff.model || eff.provider.default_model || eff.provider.models[0] || '',
      window: eff.provider.context_window || 128_000,
    }
  }
  return { model: eff.model || 'KunAIProxy (默认)', window: 128_000 }
})

function quoteText(raw: string) {
  const clean = (raw || '').trim()
  if (!clean) return
  if (!draftQuotes.value.includes(clean)) {
    draftQuotes.value.push(clean)
  }
  nextTick(() => { textareaRef.value?.focus() })
}

function removeDraftQuote(idx: number) {
  draftQuotes.value.splice(idx, 1)
  nextTick(() => { textareaRef.value?.focus() })
}

function shortMsgTime(ts?: string): string {
  if (!ts) return ''
  const full = toLocal(ts)
  const m = full.match(/(\d{2}:\d{2})/)
  return m ? m[1] : ''
}

function stripWorkflowFenceForQuote(raw: string): string {
  if (!raw) return ''
  const cleaned = raw.replace(/```(?:yaml|yml)\r?\n[\s\S]*?```/gi, '[工作流 YAML 方案]').trim()
  return cleaned.length > 500 ? `${cleaned.slice(0, 500)}…` : cleaned
}

async function copyText(text: string, label = '已复制') {
  if (!text) return
  try {
    await navigator.clipboard.writeText(text)
    message.success(label)
  } catch {
    message.error('复制失败，请手动选中复制')
  }
}

function editUserMessage(m: AiChatMessage) {
  draftQuotes.value = m.quotes ? [...m.quotes] : []
  draftInput.value = m.content || ''
  nextTick(() => { textareaRef.value?.focus() })
}

function resendUserMessage(m: AiChatMessage) {
  if (streaming.value) return
  sendPrompt(m.content, m.quotes ? [...m.quotes] : [])
}

function findPrevUserMsg(assistantIdx: number): AiChatMessage | null {
  for (let i = assistantIdx - 1; i >= 0; i--) {
    if (messages.value[i]?.role === 'user') return messages.value[i]
  }
  return null
}

function regenerateFromAssistant(assistantIdx: number) {
  if (streaming.value) return
  const prev = findPrevUserMsg(assistantIdx)
  if (!prev) return
  sendPrompt(prev.content, prev.quotes ? [...prev.quotes] : [])
}

async function onMarkdownClick(e: MouseEvent) {
  const target = (e.target as HTMLElement | null)?.closest('.ai-code-copy-btn') as HTMLElement | null
  if (!target) return
  const wrap = target.closest('.ai-code-wrap')
  const codeText = wrap?.querySelector('pre code')?.textContent || ''
  if (!codeText) return
  await copyText(codeText, '已复制代码片段')
}

function hideCtxMenu() {
  if (ctxMenu.value.show) ctxMenu.value.show = false
}

function onTimelineContextMenu(e: MouseEvent) {
  if (showHistory.value) return
  const target = e.target as HTMLElement | null
  const msgEl = target?.closest('.ai-msg') as HTMLElement | null
  const rawIdx = msgEl?.dataset?.msgIdx
  const msgIdx = rawIdx !== undefined && rawIdx !== '' ? Number(rawIdx) : null
  const msg = msgIdx !== null && !Number.isNaN(msgIdx) ? messages.value[msgIdx] : null

  let selected = ''
  const sel = window.getSelection()
  const rawSel = sel?.toString().trim() || ''
  if (rawSel && sel && scrollRef.value && sel.rangeCount) {
    const range = sel.getRangeAt(0)
    if (scrollRef.value.contains(range.commonAncestorContainer)) {
      selected = rawSel
    }
  }

  const items: CtxItem[] = []
  if (selected) {
    items.push({ key: 'copy_sel', label: '复制选中内容', shortcut: '⌘C' })
    items.push({ key: 'quote_sel', label: '引用到对话' })
    if (msg) {
      items.push({ divider: true })
      if (msg.role === 'user') {
        items.push({ key: 'copy_msg', label: '复制整条消息' })
        items.push({ key: 'edit_msg', label: '编辑重发' })
        items.push({ key: 'resend_msg', label: '重发', disabled: streaming.value })
      } else {
        if (msg.content) items.push({ key: 'copy_msg', label: '复制全文' })
        if (msgIdx !== null && findPrevUserMsg(msgIdx)) {
          items.push({ key: 'regen_msg', label: '重新生成', disabled: streaming.value })
        }
      }
    }
  } else if (msg) {
    if (msg.role === 'user') {
      items.push({ key: 'copy_msg', label: '复制消息' })
      items.push({ key: 'quote_msg', label: '引用回复' })
      items.push({ key: 'edit_msg', label: '编辑重发' })
      items.push({ key: 'resend_msg', label: '重发', disabled: streaming.value })
    } else {
      if (msg.content) {
        items.push({ key: 'copy_msg', label: '复制全文' })
        items.push({ key: 'quote_msg', label: '引用回复' })
      }
      if (msgIdx !== null && findPrevUserMsg(msgIdx)) {
        items.push({ key: 'regen_msg', label: '重新生成', disabled: streaming.value })
      }
      if (msg.workflow_yaml) {
        if (items.length) items.push({ divider: true })
        items.push({ key: 'copy_yaml', label: '复制 YAML' })
      }
    }
  } else {
    items.push({ key: 'new_chat', label: '新建对话' })
    items.push({ key: 'open_history', label: '查看历史会话' })
  }

  ctxMenu.value = {
    show: true,
    x: e.clientX,
    y: e.clientY,
    selected,
    msgIdx: msgIdx !== null && !Number.isNaN(msgIdx) ? msgIdx : null,
    items,
  }
}

async function onCtxMenuSelect(key: string) {
  const { selected, msgIdx } = ctxMenu.value
  const msg = msgIdx !== null ? messages.value[msgIdx] : null
  hideCtxMenu()
  if (key === 'copy_sel') {
    window.getSelection()?.removeAllRanges()
    await copyText(selected, '已复制选中内容')
  } else if (key === 'quote_sel') {
    window.getSelection()?.removeAllRanges()
    quoteText(selected)
  } else if (key === 'copy_msg' && msg) {
    await copyText(msg.content, msg.role === 'user' ? '已复制消息' : '已复制回复全文')
  } else if (key === 'quote_msg' && msg) {
    quoteText(msg.role === 'user' ? msg.content : stripWorkflowFenceForQuote(msg.content))
  } else if (key === 'edit_msg' && msg?.role === 'user') {
    editUserMessage(msg)
  } else if (key === 'resend_msg' && msg?.role === 'user') {
    resendUserMessage(msg)
  } else if (key === 'regen_msg' && msgIdx !== null) {
    regenerateFromAssistant(msgIdx)
  } else if (key === 'copy_yaml' && msg?.workflow_yaml) {
    await copyYaml(msg.workflow_yaml)
  } else if (key === 'new_chat') {
    startNewChat()
  } else if (key === 'open_history') {
    if (!showHistory.value) toggleHistory()
  }
}

function onGlobalPointerDown(e: MouseEvent) {
  if (!ctxMenu.value.show) return
  const el = e.target as HTMLElement | null
  if (el?.closest('.kf-ctx')) return
  hideCtxMenu()
}

function onGlobalKeydown(e: KeyboardEvent) {
  if (e.key === 'Escape') hideCtxMenu()
}

async function refreshLiveYamlLength() {
  if (!includeContext.value) { liveYamlLen.value = 0; return }
  try {
    const y = await props.getLiveYaml()
    liveYamlLen.value = (y || '').length
  } catch { /* ignore */ }
}

onMounted(() => {
  refreshLiveYamlLength()
  document.addEventListener('mousedown', onGlobalPointerDown)
  document.addEventListener('keydown', onGlobalKeydown)
  if (props.visible !== false) restoreLatestSession()
})
onUnmounted(() => {
  document.removeEventListener('mousedown', onGlobalPointerDown)
  document.removeEventListener('keydown', onGlobalKeydown)
})
watch(() => props.visible, (v) => {
  if (v) {
    refreshLiveYamlLength()
    restoreLatestSession()
  } else {
    hideCtxMenu()
  }
})
watch(() => props.pipelineId, (val, oldVal) => {
  refreshLiveYamlLength()
  if (val !== oldVal) {
    autoRestored.value = false
    if (streaming.value) stopStreaming()
    sessionId.value = ''
    sessionTitle.value = ''
    messages.value = []
    draftQuotes.value = []
    if (props.visible !== false) restoreLatestSession()
  }
})
watch(includeContext, (v) => { if (v) refreshLiveYamlLength(); else liveYamlLen.value = 0 })
const sessionId = ref<string>('')
const sessionTitle = ref<string>('')
const autoRestored = ref(false)
const restoringSession = ref(false)

async function restoreLatestSession() {
  if (!props.pipelineId || autoRestored.value || sessionId.value || messages.value.length || streaming.value) {
    return
  }
  restoringSession.value = true
  try {
    const res = await api.get('/ai/sessions', { pipeline_id: props.pipelineId })
    const list: AiChatSession[] = Array.isArray(res) ? res : []
    autoRestored.value = true
    if (list.length && !sessionId.value && !messages.value.length) {
      sessions.value = list
      await openSession(list[0])
    }
  } catch {
    autoRestored.value = true
  } finally {
    restoringSession.value = false
  }
}

const showHistory = ref(false)
const historySearch = ref('')
const historyLoading = ref(false)
const sessions = ref<AiChatSession[]>([])
const renamingId = ref<string | null>(null)
const renamingTitle = ref('')

const expandedYaml = ref<Record<string, boolean>>({})
const expandedReasoning = ref<Record<string, boolean>>({})

const scrollRef = ref<HTMLElement | null>(null)
const stickBottom = ref(true)
let abortCtrl: AbortController | null = null

const subtitle = computed(() => {
  const name = props.workflowName?.trim() || '新建工作流'
  return props.projectName ? `${name} · ${props.projectName}` : name
})

function onTimelineScroll() {
  hideCtxMenu()
  const el = scrollRef.value
  if (!el) return
  stickBottom.value = el.scrollHeight - el.scrollTop - el.clientHeight < 64
}

async function scrollToBottom(force = false) {
  await nextTick()
  const el = scrollRef.value
  if (!el) return
  if (force || stickBottom.value) {
    el.scrollTop = el.scrollHeight
  }
}

function startNewChat() {
  if (streaming.value) stopStreaming()
  autoRestored.value = true
  hideCtxMenu()
  sessionId.value = ''
  sessionTitle.value = ''
  messages.value = []
  draftQuotes.value = []
  showHistory.value = false
  expandedYaml.value = {}
  expandedReasoning.value = {}
}

function stopStreaming() {
  abortCtrl?.abort()
  abortCtrl = null
  streaming.value = false
  const last = messages.value[messages.value.length - 1]
  if (last && last.role === 'assistant' && last.streaming) {
    last.streaming = false
    if (!last.content.trim()) {
      last.content = '（已停止生成）'
    }
  }
}

async function loadHistory() {
  historyLoading.value = true
  try {
    const res = await api.get('/ai/sessions', {
      pipeline_id: props.pipelineId || undefined,
      q: historySearch.value.trim() || undefined,
    })
    sessions.value = Array.isArray(res) ? res : []
  } catch (e) {
    message.error(errMsg(e))
  } finally {
    historyLoading.value = false
  }
}

function toggleHistory() {
  hideCtxMenu()
  showHistory.value = !showHistory.value
  if (showHistory.value) loadHistory()
}

async function openSession(s: AiChatSession) {
  if (streaming.value) stopStreaming()
  try {
    const res = await api.get(`/ai/sessions/${s.id}`)
    sessionId.value = res.session.id
    sessionTitle.value = res.session.title
    messages.value = (res.messages || []).map((m: any) => {
      const isUser = m.role === 'user'
      const parsed = isUser ? splitQuotedPrompt(String(m.content || '')) : { quotes: [], text: String(m.content || '') }
      return {
        id: m.id,
        seq: m.seq,
        role: m.role,
        content: parsed.text,
        raw_prompt: m.content || '',
        quotes: parsed.quotes,
        workflow_yaml: m.workflow_yaml || '',
        workflow_summary: m.workflow_summary || null,
        dry_run: m.dry_run || null,
        trace_id: m.trace_id || '',
        created_at: m.created_at,
      }
    })
    showHistory.value = false
    await scrollToBottom(true)
  } catch (e) {
    message.error(errMsg(e))
  }
}

function beginRename(s: AiChatSession) {
  renamingId.value = s.id
  renamingTitle.value = s.title
}

async function commitRename(s: AiChatSession) {
  const title = renamingTitle.value.trim()
  renamingId.value = null
  if (!title || title === s.title) return
  try {
    await api.put(`/ai/sessions/${s.id}`, { title })
    s.title = title
    if (sessionId.value === s.id) sessionTitle.value = title
  } catch (e) {
    message.error(errMsg(e))
  }
}

async function removeSession(s: AiChatSession) {
  const ok = await confirmDialog(dialog, {
    title: '删除历史会话',
    content: `确认删除会话「${s.title}」？`,
    positiveText: '删除',
    negativeText: '取消',
  })
  if (!ok) return
  try {
    await api.del(`/ai/sessions/${s.id}`)
    sessions.value = sessions.value.filter(x => x.id !== s.id)
    if (sessionId.value === s.id) startNewChat()
  } catch (e) {
    message.error(errMsg(e))
  }
}

async function sendPrompt(overrideText?: string, overrideQuotes?: string[]) {
  const text = (overrideText ?? draftInput.value).trim()
  const quotes = overrideQuotes !== undefined ? overrideQuotes.filter(Boolean) : [...draftQuotes.value]
  if (!text || streaming.value) return
  if (overrideText === undefined) {
    draftInput.value = ''
    draftQuotes.value = []
  }

  const composed = composeQuotedPrompt(quotes, text)
  let currentYaml = ''
  if (includeContext.value) {
    try {
      currentYaml = await props.getLiveYaml()
      liveYamlLen.value = (currentYaml || '').length
    } catch {
      currentYaml = ''
    }
  }

  const userMsg: AiChatMessage = {
    id: 'u_' + Math.random().toString(36).slice(2, 9),
    role: 'user',
    content: text,
    raw_prompt: composed,
    quotes,
    created_at: new Date().toISOString().replace('T', ' ').slice(0, 19),
  }
  const assistantMsg: AiChatMessage = {
    id: 'a_' + Math.random().toString(36).slice(2, 9),
    role: 'assistant',
    content: '',
    reasoning: '',
    streaming: true,
  }
  messages.value.push(userMsg, assistantMsg)
  stickBottom.value = true
  await scrollToBottom(true)

  streaming.value = true
  abortCtrl = new AbortController()
  const eff = resolveEffectiveAiSelection()

  try {
    await streamWorkflowChat(
      {
        session_id: sessionId.value || undefined,
        pipeline_id: props.pipelineId || '',
        project_id: props.projectId || '',
        workflow_name: props.workflowName || '',
        current_yaml: currentYaml,
        include_context: includeContext.value,
        message: composed,
        mode: eff?.mode || 'api',
        provider_id: eff?.mode === 'api' && eff.provider_id ? eff.provider_id : undefined,
        model: eff?.mode === 'api' && eff.model ? eff.model : undefined,
        local_command: eff?.mode === 'local_cli' ? eff.local_command : undefined,
        local_model: eff?.mode === 'local_cli' ? eff.local_model : undefined,
        reasoning_effort: eff?.mode === 'local_cli' ? eff.reasoning_effort : undefined,
      },
      {
        onMeta(data) {
          if (data?.session_id) sessionId.value = data.session_id
          if (data?.title) sessionTitle.value = data.title
          if (data?.trace_id) assistantMsg.trace_id = data.trace_id
          if (data?.user_message_id) userMsg.id = data.user_message_id
          if (data?.assistant_message_id) assistantMsg.id = data.assistant_message_id
        },
        onReasoning(chunk) {
          assistantMsg.reasoning = (assistantMsg.reasoning || '') + chunk
          scrollToBottom()
        },
        onDelta(chunk) {
          assistantMsg.content += chunk
          scrollToBottom()
        },
        onDone(data) {
          assistantMsg.streaming = false
          if (data?.message_id) assistantMsg.id = data.message_id
          if (data?.trace_id) assistantMsg.trace_id = data.trace_id
          if (data?.content) assistantMsg.content = data.content
          if (data?.reasoning) assistantMsg.reasoning = data.reasoning
          if (data?.workflow_yaml) assistantMsg.workflow_yaml = data.workflow_yaml
          if (data?.workflow_summary) assistantMsg.workflow_summary = data.workflow_summary
          if (data?.dry_run) assistantMsg.dry_run = data.dry_run
          scrollToBottom(true)
        },
        onError(err) {
          assistantMsg.streaming = false
          assistantMsg.error = err
          scrollToBottom(true)
        },
      },
      abortCtrl.signal,
    )
  } catch (e: any) {
    if (e?.name !== 'AbortError') {
      assistantMsg.streaming = false
      assistantMsg.error = errMsg(e)
    }
  } finally {
    assistantMsg.streaming = false
    streaming.value = false
    abortCtrl = null
  }
}

function onInputKeydown(e: KeyboardEvent) {
  if (e.key === 'Enter' && !e.shiftKey && !e.isComposing) {
    e.preventDefault()
    sendPrompt()
  }
}

function autoFixErrors(m: AiChatMessage) {
  const errs = m.dry_run?.errors || []
  if (!errs.length) return
  const prompt = `上一版生成的工作流预检失败，请根据以下错误直接修复并输出完整的新 YAML：\n${errs.map(e => `- ${e}`).join('\n')}`
  sendPrompt(prompt)
}

function applyYamlFromCard(m: AiChatMessage) {
  if (!m.workflow_yaml) return
  if (props.isReadOnly) {
    message.warning('当前处于「仓库 YAML 只读绑定」模式，请先解锁本地试编辑或解绑后再应用；你也可以先复制 YAML。')
    return
  }
  emit('apply-yaml', m.workflow_yaml)
  m.applied = true
}

async function copyYaml(yaml?: string) {
  if (!yaml) return
  try {
    await navigator.clipboard.writeText(yaml)
    message.success('已复制 YAML')
  } catch {
    message.error('复制失败，请手动选中复制')
  }
}

async function recheckPreview(m: AiChatMessage) {
  if (!m.workflow_yaml) return
  recheckingId.value = m.id
  try {
    const res = await api.post('/ai/workflow/preview', { yaml: m.workflow_yaml })
    if (res?.workflow_summary) m.workflow_summary = res.workflow_summary
    if (res?.dry_run) m.dry_run = res.dry_run
    message.success(res?.dry_run?.ok ? '重新预检通过' : '预检发现问题，请查看卡片提示')
  } catch (e) {
    message.error(errMsg(e))
  } finally {
    recheckingId.value = null
  }
}

function openAiTrace(traceId?: string) {
  if (!traceId) return
  router.push({ path: '/ai-settings', query: { tab: 'traces', kind: 'ai', trace: traceId } })
}

watch(historySearch, () => {
  if (showHistory.value) loadHistory()
})
watch(() => props.pipelineId, () => {
  if (showHistory.value) loadHistory()
})
</script>

<template>
  <div class="ai-panel">
    <!-- 顶栏（参考 KunTerminal header.rs） -->
    <div class="ai-hd">
      <div class="ai-hd-icon"><Sparkles :size="15" /></div>
      <div class="ai-hd-meta">
        <div class="ai-hd-title">工作流 AI 助手</div>
        <div class="ai-hd-sub" :title="subtitle">{{ sessionTitle || subtitle }}</div>
      </div>
      <div class="ai-hd-actions">
        <button type="button" class="ai-icon-btn" title="新建对话" @click="startNewChat">
          <Plus :size="15" />
        </button>
        <button type="button" class="ai-icon-btn" :class="{ active: showHistory }" title="历史会话" @click="toggleHistory">
          <History :size="14.5" />
        </button>
        <button type="button" class="ai-icon-btn" title="收起 AI 助手" @click="emit('close')">
          <X :size="15" />
        </button>
      </div>
    </div>

    <!-- 历史会话抽屉 -->
    <div v-if="showHistory" class="ai-history-drawer">
      <div class="ai-history-top">
        <n-input v-model:value="historySearch" size="small" clearable placeholder="搜索历史会话..." />
      </div>
      <n-spin :show="historyLoading" style="flex:1;min-height:0">
        <div class="ai-history-list">
          <div v-if="!sessions.length" class="ai-history-empty">暂无历史会话</div>
          <div
            v-for="s in sessions"
            :key="s.id"
            class="ai-history-item"
            :class="{ active: sessionId === s.id }"
            @click="renamingId !== s.id && openSession(s)"
          >
            <div v-if="renamingId === s.id" class="ai-rename-box" @click.stop>
              <n-input
                v-model:value="renamingTitle"
                size="tiny"
                autofocus
                @keyup.enter="commitRename(s)"
                @blur="commitRename(s)"
              />
            </div>
            <template v-else>
              <div class="ai-history-title">{{ s.title }}</div>
              <div class="ai-history-meta">
                <span>{{ s.model || s.provider_label || 'AI' }}</span>
                <span>{{ toLocal(s.updated_at) }}</span>
              </div>
              <div class="ai-history-ops" @click.stop>
                <button type="button" title="重命名" @click="beginRename(s)"><Edit3 :size="12" /></button>
                <button type="button" title="删除" @click="removeSession(s)"><Trash2 :size="12" /></button>
              </div>
            </template>
          </div>
        </div>
      </n-spin>
    </div>

    <!-- 消息时间线（自定义右键菜单，屏蔽系统右键菜单） -->
    <div v-else ref="scrollRef" class="ai-timeline" @scroll="onTimelineScroll" @contextmenu.prevent="onTimelineContextMenu">
      <div v-if="restoringSession && !messages.length" class="ai-thinking" style="justify-content:center;padding:36px 0">
        <span class="ai-pulse-dot"></span>
        正在恢复最近对话…
      </div>
      <div v-else-if="!messages.length" class="ai-welcome">
        <div class="ai-welcome-badge"><Wand2 :size="20" /></div>
        <div class="ai-welcome-title">对话生成或改造 KunAIFlow 工作流</div>
        <div class="ai-welcome-desc">
          已接入当前项目的服务器、探针插件动作、工具链与凭据名称（不含密文）。生成的 YAML 会自动执行 <b>Dry Run 预检</b>，确认后再一键应用到画布，随时支持 <code>Ctrl/⌘+Z</code> 撤销。
        </div>
        <div class="ai-starters">
          <button
            v-for="prompt in STARTER_PROMPTS"
            :key="prompt"
            type="button"
            class="ai-starter-chip"
            @click="sendPrompt(prompt)"
          >
            <Sparkles :size="12" class="ai-starter-ico" />
            <span>{{ prompt }}</span>
          </button>
        </div>
      </div>

      <template v-else>
        <div v-for="(m, mi) in messages" :key="m.id" class="ai-msg" :class="m.role" :data-msg-idx="mi">
          <template v-if="m.role === 'user'">
            <div class="ai-user-bubble">
              <div v-if="m.quotes?.length" class="ai-quote-list sent">
                <div v-for="(q, qi) in m.quotes" :key="qi" class="ai-quote-strip">
                  <span class="ai-quote-text">{{ q }}</span>
                </div>
              </div>
              <div class="ai-user-text">{{ m.content }}</div>
            </div>
            <div class="ai-msg-actions user-actions">
              <button type="button" class="ai-act-btn" title="复制消息" @click="copyText(m.content, '已复制消息')">
                <Copy :size="12" />
              </button>
              <button type="button" class="ai-act-btn" title="引用回复" @click="quoteText(m.content)">
                <Reply :size="12" />
              </button>
              <button type="button" class="ai-act-btn" title="编辑重发" @click="editUserMessage(m)">
                <Edit3 :size="12" />
              </button>
              <button type="button" class="ai-act-btn" :disabled="streaming" title="重发" @click="resendUserMessage(m)">
                <ArrowUp :size="12" />
              </button>
              <span v-if="shortMsgTime(m.created_at)" class="ai-act-time kf-num">{{ shortMsgTime(m.created_at) }}</span>
            </div>
          </template>

          <template v-else>
            <div v-if="m.reasoning" class="ai-reasoning">
              <button
                type="button"
                class="ai-reasoning-hd"
                @click="expandedReasoning[m.id] = !expandedReasoning[m.id]"
              >
                <ChevronDown v-if="expandedReasoning[m.id]" :size="12" />
                <ChevronRight v-else :size="12" />
                <span>思考过程</span>
              </button>
              <div v-if="expandedReasoning[m.id]" class="ai-reasoning-body">{{ m.reasoning }}</div>
            </div>

            <div
              v-if="m.content"
              class="ai-assistant-md"
              @click="onMarkdownClick"
              v-html="renderSafeMarkdown(m.content, !!m.workflow_yaml || !!m.streaming)"
            ></div>

            <div v-if="m.streaming && !m.content" class="ai-thinking">
              <span class="ai-pulse-dot"></span>
              正在思考与规划工作流…
            </div>

            <div v-if="m.error" class="ai-error-box">
              <AlertTriangle :size="13" style="flex-shrink:0;margin-top:1px" />
              <span style="flex:1;min-width:0">{{ m.error }}</span>
              <button
                v-if="findPrevUserMsg(mi)"
                type="button"
                class="ai-err-retry"
                :disabled="streaming"
                @click="regenerateFromAssistant(mi)"
              >
                <RotateCw :size="11" />
                重试
              </button>
            </div>

            <!-- 工作流变更预览与预检应用卡片 -->
            <div v-if="m.workflow_yaml" class="wf-card">
              <div class="wf-card-hd">
                <div class="wf-card-title">
                  <Sparkles :size="13" class="wf-card-ico" />
                  <span>{{ m.workflow_summary?.name || '生成的工作流方案' }}</span>
                </div>
                <span
                  v-if="m.dry_run"
                  class="wf-status-pill"
                  :class="m.dry_run.ok ? (m.dry_run.warnings?.length ? 'warn' : 'ok') : 'err'"
                >
                  <CheckCircle2 v-if="m.dry_run.ok && !m.dry_run.warnings?.length" :size="11.5" />
                  <AlertTriangle v-else :size="11.5" />
                  {{ m.dry_run.ok ? (m.dry_run.warnings?.length ? `通过 · ${m.dry_run.warnings.length} 警告` : '预检通过') : `${m.dry_run.errors?.length || 1} 处错误` }}
                </span>
              </div>

              <div v-if="m.workflow_summary" class="wf-card-meta">
                <span>{{ m.workflow_summary.jobs_count }} 个分支</span>
                <span>·</span>
                <span>{{ m.workflow_summary.steps_count }} 个步骤</span>
                <template v-if="m.workflow_summary.inputs_count">
                  <span>·</span>
                  <span>{{ m.workflow_summary.inputs_count }} 个入参</span>
                </template>
              </div>

              <div v-if="m.workflow_summary?.jobs?.length" class="wf-jobs-preview">
                <div v-for="j in m.workflow_summary.jobs" :key="j.key" class="wf-job-row">
                  <div class="wf-job-top">
                    <b>{{ j.name }}</b>
                    <span class="wf-job-tag kf-mono">{{ j.target }}</span>
                    <span v-if="j.needs?.length" class="wf-job-needs kf-mono">← {{ j.needs.join(', ') }}</span>
                  </div>
                  <div class="wf-step-chips">
                    <span
                      v-for="(st, si) in j.steps"
                      :key="si"
                      class="wf-step-chip"
                      :style="{ '--dot-c': KIND_COLOR[st.kind] || 'var(--kf-primary)' }"
                    >
                      <span class="wf-step-dot"></span>
                      {{ st.name }}
                    </span>
                  </div>
                </div>
              </div>

              <div v-if="m.dry_run?.errors?.length" class="wf-issues err">
                <div v-for="(err, ei) in m.dry_run.errors" :key="ei">• {{ err }}</div>
              </div>
              <div v-if="m.dry_run?.warnings?.length" class="wf-issues warn">
                <div v-for="(w, wi) in m.dry_run.warnings" :key="wi">• {{ w }}</div>
              </div>

              <button
                type="button"
                class="wf-yaml-toggle"
                @click="expandedYaml[m.id] = !expandedYaml[m.id]"
              >
                <ChevronDown v-if="expandedYaml[m.id]" :size="12" />
                <ChevronRight v-else :size="12" />
                <span>{{ expandedYaml[m.id] ? '收起 YAML 源码' : '展开查看 YAML 源码' }}</span>
              </button>
              <pre v-if="expandedYaml[m.id]" class="wf-yaml-pre kf-mono">{{ m.workflow_yaml }}</pre>

              <div class="wf-card-actions">
                <n-button
                  v-if="m.dry_run && !m.dry_run.ok"
                  size="tiny"
                  type="warning"
                  secondary
                  :disabled="streaming"
                  @click="autoFixErrors(m)"
                >
                  <template #icon><Wrench :size="12" /></template>
                  让 AI 自动修复
                </n-button>
                <n-button size="tiny" quaternary :loading="recheckingId === m.id" @click="recheckPreview(m)">
                  <template #icon><RefreshCw :size="12" /></template>
                  重新预检
                </n-button>
                <n-button size="tiny" quaternary @click="copyYaml(m.workflow_yaml)">
                  <template #icon><Copy :size="12" /></template>
                  复制 YAML
                </n-button>
                <div style="flex:1"></div>
                <n-button
                  size="tiny"
                  :type="m.applied ? 'success' : 'primary'"
                  @click="applyYamlFromCard(m)"
                >
                  <template #icon>
                    <Check v-if="m.applied" :size="12" />
                    <Sparkles v-else :size="12" />
                  </template>
                  {{ m.applied ? '已应用（可再次覆盖）' : '应用到画布' }}
                </n-button>
              </div>
              <div v-if="m.applied" class="wf-post-apply">
                <span class="wf-post-tip">已写入画布</span>
                <div class="wf-post-btns">
                  <n-button size="tiny" quaternary @click="emit('undo')">
                    <template #icon><Undo2 :size="11.5" /></template>
                    撤销 (⌘Z)
                  </n-button>
                  <n-button size="tiny" type="primary" secondary @click="emit('save-and-run')">
                    <template #icon><Play :size="11.5" /></template>
                    保存并试跑
                  </n-button>
                </div>
              </div>
            </div>

            <div v-if="!m.streaming && (m.content || m.trace_id)" class="ai-msg-actions assistant-actions">
              <div class="ai-act-left">
                <button v-if="m.content" type="button" class="ai-act-btn" title="复制全文" @click="copyText(m.content, '已复制回复全文')">
                  <Copy :size="12" />
                </button>
                <button v-if="m.content" type="button" class="ai-act-btn" title="引用回复" @click="quoteText(stripWorkflowFenceForQuote(m.content))">
                  <Reply :size="12" />
                </button>
                <button v-if="findPrevUserMsg(mi)" type="button" class="ai-act-btn" :disabled="streaming" title="重新生成" @click="regenerateFromAssistant(mi)">
                  <RotateCw :size="12" />
                </button>
              </div>
              <button
                v-if="m.trace_id"
                type="button"
                class="ai-trace-pill kf-mono"
                title="在「AI 与 MCP 中心 · 调用追踪」中查看完整链路"
                @click="openAiTrace(m.trace_id)"
              >
                <Activity :size="10.5" />
                <span>{{ m.trace_id }}</span>
              </button>
            </div>
          </template>
        </div>
      </template>
    </div>

    <!-- 底部输入区（1:1 对齐 KunTerminal composer.rs） -->
    <div class="ai-composer-wrap">
      <div class="ai-composer-box">
        <div v-if="draftQuotes.length" class="ai-quote-list draft">
          <div v-for="(q, qi) in draftQuotes" :key="qi" class="ai-quote-strip draft">
            <span class="ai-quote-text">{{ q }}</span>
            <button type="button" class="ai-quote-rm" title="移除引用" @click="removeDraftQuote(qi)">
              <X :size="12" />
            </button>
          </div>
        </div>
        <textarea
          ref="textareaRef"
          v-model="draftInput"
          class="ai-textarea"
          rows="2"
          :disabled="streaming"
          placeholder="描述你想要的工作流，Enter 发送，Shift+Enter 换行…"
          @keydown="onInputKeydown"
        ></textarea>
        <div class="ai-composer-foot">
          <div class="ai-foot-left">
            <button
              type="button"
              class="ai-ctx-chip"
              :class="{ active: includeContext }"
              :title="includeContext ? '点击切换为从零生成（不附带当前 YAML）' : '点击附带当前画布 YAML 上下文'"
              @click="includeContext = !includeContext"
            >
              <span class="ai-ctx-dot"></span>
              {{ includeContext ? '携带画布' : '从零生成' }}
            </button>
            <span v-if="isReadOnly" class="ai-ro-pill" title="当前绑定仓库 YAML，仅可预览复制或解锁后应用">只读</span>
          </div>
          <div class="ai-foot-spacer"></div>
          <div class="ai-foot-right">
            <AiModelPicker @changed="refreshLiveYamlLength" />
            <AiContextRing
              :messages="messages"
              :draft-input="draftInput"
              :include-context="includeContext"
              :live-yaml-length="liveYamlLen"
              :active-model="activeContextInfo.model"
              :context-window="activeContextInfo.window"
              @update:include-context="(v: boolean) => (includeContext = v)"
              @new-chat="startNewChat"
            />
            <button
              v-if="streaming"
              type="button"
              class="ai-send-btn stop"
              title="停止生成"
              @click="stopStreaming"
            >
              <Square :size="11" fill="currentColor" />
            </button>
            <button
              v-else
              type="button"
              class="ai-send-btn"
              :disabled="!draftInput.trim()"
              title="发送 · Enter"
              @click="sendPrompt()"
            >
              <ArrowUp :size="15" :stroke-width="2.3" />
            </button>
          </div>
        </div>
      </div>
    </div>

    <KfContextMenu
      :show="ctxMenu.show"
      :x="ctxMenu.x"
      :y="ctxMenu.y"
      :items="ctxMenu.items"
      @select="onCtxMenuSelect"
    />
  </div>
</template>

<style scoped>
.ai-panel { position: relative; display: flex; flex-direction: column; height: 100%; background: var(--kf-surface); overflow: hidden; }

.ai-hd { height: 48px; flex-shrink: 0; display: flex; align-items: center; gap: 8px; padding: 0 10px 0 12px; border-bottom: 1px solid var(--kf-border); }
.ai-hd-icon { width: 26px; height: 26px; border-radius: 7px; background: var(--kf-primary-soft); color: var(--kf-primary); display: flex; align-items: center; justify-content: center; flex-shrink: 0; }
.ai-hd-meta { flex: 1; min-width: 0; display: flex; flex-direction: column; }
.ai-hd-title { font-size: 12.5px; font-weight: 700; color: var(--kf-ink); line-height: 1.25; }
.ai-hd-sub { font-size: 11px; color: var(--kf-muted); overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
.ai-hd-actions { display: flex; align-items: center; gap: 2px; flex-shrink: 0; }
.ai-icon-btn { width: 26px; height: 26px; border: none; background: transparent; color: var(--kf-muted); border-radius: 6px; display: inline-flex; align-items: center; justify-content: center; cursor: pointer; }
.ai-icon-btn:hover { background: var(--kf-surface-soft); color: var(--kf-ink); }
.ai-icon-btn.active { background: var(--kf-primary-soft); color: var(--kf-primary); }

.ai-history-drawer { flex: 1; min-height: 0; display: flex; flex-direction: column; padding: 10px; gap: 8px; }
.ai-history-list { display: flex; flex-direction: column; gap: 6px; overflow-y: auto; max-height: 100%; }
.ai-history-empty { text-align: center; padding: 36px 12px; font-size: 12px; color: var(--kf-muted); }
.ai-history-item { position: relative; border: 1px solid var(--kf-border); border-radius: 7px; padding: 8px 10px; cursor: pointer; transition: all 0.14s; }
.ai-history-item:hover { background: var(--kf-surface-soft); border-color: var(--kf-border-strong); }
.ai-history-item.active { border-color: var(--kf-primary-border); background: var(--kf-primary-soft); }
.ai-history-title { font-size: 12.5px; font-weight: 600; color: var(--kf-ink); padding-right: 44px; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
.ai-history-meta { display: flex; justify-content: space-between; font-size: 11px; color: var(--kf-muted); margin-top: 3px; gap: 8px; }
.ai-history-ops { position: absolute; top: 7px; right: 7px; display: flex; gap: 2px; opacity: 0; transition: opacity 0.12s; }
.ai-history-item:hover .ai-history-ops { opacity: 1; }
.ai-history-ops button { border: none; background: transparent; color: var(--kf-muted); width: 20px; height: 20px; border-radius: 4px; display: inline-flex; align-items: center; justify-content: center; cursor: pointer; }
.ai-history-ops button:hover { background: var(--kf-surface-hover); color: var(--kf-ink); }

.ai-timeline { flex: 1; min-height: 0; overflow-y: auto; padding: 12px; display: flex; flex-direction: column; gap: 12px; }
.ai-timeline::-webkit-scrollbar,
.ai-history-list::-webkit-scrollbar { width: 4px; height: 4px; }
.ai-timeline::-webkit-scrollbar-thumb,
.ai-history-list::-webkit-scrollbar-thumb { background: transparent; border-radius: 99px; }
.ai-timeline:hover::-webkit-scrollbar-thumb,
.ai-history-list:hover::-webkit-scrollbar-thumb { background: color-mix(in srgb, var(--kf-muted) 30%, transparent); }

.ai-welcome { display: flex; flex-direction: column; align-items: center; text-align: center; padding: 26px 10px 14px; gap: 8px; }
.ai-welcome-badge { width: 38px; height: 38px; border-radius: 11px; background: var(--kf-primary-soft); color: var(--kf-primary); border: 1px solid var(--kf-primary-border); display: flex; align-items: center; justify-content: center; }
.ai-welcome-title { font-size: 13.5px; font-weight: 650; color: var(--kf-ink); margin-top: 2px; }
.ai-welcome-desc { font-size: 11.5px; color: var(--kf-muted); line-height: 1.65; max-width: 310px; }
.ai-welcome-desc code { background: var(--kf-surface-soft); border: 1px solid var(--kf-border); padding: 0 4px; border-radius: 4px; font-size: 10.5px; }
.ai-starters { width: 100%; display: flex; flex-direction: column; gap: 6px; margin-top: 10px; }
.ai-starter-chip { width: 100%; border: 1px solid var(--kf-border); background: var(--kf-surface); color: var(--kf-ink-2); border-radius: 8px; padding: 8px 11px; font-size: 12px; text-align: left; display: flex; align-items: flex-start; gap: 8px; cursor: pointer; transition: border-color 0.14s, background-color 0.14s, color 0.14s; line-height: 1.45; }
.ai-starter-chip:hover { border-color: var(--kf-primary-border); background: var(--kf-primary-soft); color: var(--kf-primary); }
.ai-starter-ico { flex-shrink: 0; margin-top: 2px; color: var(--kf-primary); opacity: 0.85; }

.ai-msg { display: flex; flex-direction: column; gap: 4px; }
.ai-msg.user { align-items: flex-end; }
.ai-user-bubble { max-width: 92%; padding: 8px 11px; border-radius: 10px 10px 3px 10px; background: var(--kf-primary-soft); border: 1px solid var(--kf-primary-border); color: var(--kf-ink); font-size: 12.5px; line-height: 1.5; white-space: pre-wrap; word-break: break-word; display: flex; flex-direction: column; gap: 6px; }
.ai-user-text { white-space: pre-wrap; word-break: break-word; }

.ai-quote-list { display: flex; flex-direction: column; gap: 4px; min-width: 0; }
.ai-quote-list.draft { max-height: 108px; overflow-y: auto; padding-bottom: 4px; border-bottom: 1px dashed var(--kf-border); }
.ai-quote-strip { position: relative; display: flex; align-items: center; gap: 6px; padding: 4px 8px 4px 10px; border-radius: 6px; background: color-mix(in srgb, var(--kf-primary) 9%, transparent); overflow: hidden; }
.ai-quote-strip::before { content: ''; position: absolute; left: 0; top: 4px; bottom: 4px; width: 2.5px; border-radius: 99px; background: var(--kf-primary); opacity: 0.72; }
.ai-quote-strip.draft { background: var(--kf-surface); border: 1px solid var(--kf-border); padding-right: 4px; }
.ai-quote-text { flex: 1; min-width: 0; font-size: 11.5px; line-height: 1.45; color: var(--kf-muted); display: -webkit-box; -webkit-line-clamp: 2; -webkit-box-orient: vertical; overflow: hidden; }
.ai-quote-rm { width: 20px; height: 20px; flex-shrink: 0; border: none; border-radius: 5px; background: transparent; color: var(--kf-muted); display: inline-flex; align-items: center; justify-content: center; cursor: pointer; }
.ai-quote-rm:hover { background: var(--kf-surface-hover); color: var(--kf-ink); }

.ai-msg-actions { display: flex; align-items: center; gap: 2px; min-height: 22px; }
.ai-msg-actions.user-actions { justify-content: flex-end; }
.ai-msg-actions.assistant-actions { justify-content: space-between; margin-top: 2px; gap: 8px; }
.ai-act-left { display: inline-flex; align-items: center; gap: 2px; }
.ai-act-btn { width: 22px; height: 22px; border: none; border-radius: 5px; background: transparent; color: var(--kf-muted); display: inline-flex; align-items: center; justify-content: center; cursor: pointer; transition: background-color 0.12s, color 0.12s; }
.ai-act-btn:hover:not(:disabled) { background: var(--kf-surface-soft); color: var(--kf-primary); }
.ai-act-btn:disabled { opacity: 0.35; cursor: not-allowed; }
.ai-act-time { font-size: 10.5px; color: var(--kf-muted); margin-left: 4px; opacity: 0.85; }

.ai-reasoning { border: 1px solid var(--kf-border); border-radius: 7px; background: var(--kf-surface-soft); overflow: hidden; }
.ai-reasoning-hd { width: 100%; border: none; background: transparent; padding: 5px 8px; display: flex; align-items: center; gap: 4px; font-size: 11px; color: var(--kf-muted); cursor: pointer; }
.ai-reasoning-body { padding: 6px 8px; border-top: 1px dashed var(--kf-border); font-size: 11px; color: var(--kf-muted); white-space: pre-wrap; line-height: 1.5; max-height: 160px; overflow-y: auto; }

.ai-assistant-md { font-size: 12.5px; color: var(--kf-ink); line-height: 1.6; word-break: break-word; }
.ai-assistant-md :deep(.ai-md-p) { margin: 0 0 6px; }
.ai-assistant-md :deep(.ai-md-h) { margin: 8px 0 4px; font-size: 12.5px; font-weight: 700; color: var(--kf-ink); }
.ai-assistant-md :deep(.ai-md-list) { margin: 0 0 6px; padding-left: 18px; }
.ai-assistant-md :deep(.ai-inline-code) { font-family: 'JetBrains Mono', Menlo, monospace; font-size: 11.5px; padding: 1px 4px; border-radius: 4px; background: var(--kf-surface-soft); border: 1px solid var(--kf-border); }
.ai-assistant-md :deep(.ai-code-wrap) { margin: 6px 0; border-radius: 7px; border: 1px solid var(--kf-border); overflow: hidden; background: var(--kf-surface-soft); }
.ai-assistant-md :deep(.ai-code-head) { display: flex; align-items: center; justify-content: space-between; padding: 4px 9px; border-bottom: 1px solid var(--kf-border); background: var(--kf-surface); }
.ai-assistant-md :deep(.ai-code-lang) { font-size: 10px; font-weight: 600; color: var(--kf-muted); text-transform: uppercase; letter-spacing: 0.03em; }
.ai-assistant-md :deep(.ai-code-copy-btn) { border: 1px solid var(--kf-border); background: var(--kf-surface-soft); color: var(--kf-ink-2); font-size: 10.5px; padding: 1px 7px; border-radius: 4px; cursor: pointer; }
.ai-assistant-md :deep(.ai-code-copy-btn:hover) { border-color: var(--kf-primary-border); color: var(--kf-primary); background: var(--kf-primary-soft); }
.ai-assistant-md :deep(.ai-code-block) { position: relative; margin: 0; padding: 9px 10px; background: var(--kf-surface-soft); overflow-x: auto; font-family: 'JetBrains Mono', Menlo, monospace; font-size: 11.5px; line-height: 1.5; }
.ai-assistant-md :deep(.ai-yaml-streaming) { padding: 8px 10px; border-radius: 7px; border: 1px dashed var(--kf-primary-border); background: var(--kf-primary-soft); color: var(--kf-primary); font-size: 11.5px; }

.ai-thinking { display: inline-flex; align-items: center; gap: 6px; font-size: 12px; color: var(--kf-muted); padding: 4px 0; }
.ai-pulse-dot { width: 7px; height: 7px; border-radius: 50%; background: var(--kf-primary); animation: ai-pulse 1.1s ease-in-out infinite; }
@keyframes ai-pulse { 0%, 100% { opacity: 0.35; transform: scale(0.9); } 50% { opacity: 1; transform: scale(1.1); } }

.ai-error-box { display: flex; align-items: center; gap: 6px; padding: 7px 10px; border-radius: 7px; background: var(--kf-danger-bg); border: 1px solid var(--kf-danger-border); color: var(--kf-danger-ink); font-size: 12px; line-height: 1.4; }
.ai-err-retry { flex-shrink: 0; display: inline-flex; align-items: center; gap: 4px; border: 1px solid var(--kf-danger-border); background: var(--kf-surface); color: var(--kf-danger-ink); font-size: 11px; font-weight: 500; padding: 2px 8px; border-radius: 5px; cursor: pointer; }
.ai-err-retry:hover:not(:disabled) { background: var(--kf-danger-bg); }

.wf-card { border: 1px solid var(--kf-primary-border); border-radius: 9px; background: var(--kf-surface); padding: 10px; display: flex; flex-direction: column; gap: 8px; }
.wf-card-hd { display: flex; align-items: center; justify-content: space-between; gap: 8px; }
.wf-card-title { display: flex; align-items: center; gap: 5px; font-size: 12.5px; font-weight: 650; color: var(--kf-ink); min-width: 0; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
.wf-card-ico { color: var(--kf-primary); flex-shrink: 0; }
.wf-status-pill { display: inline-flex; align-items: center; gap: 3px; font-size: 11px; font-weight: 600; padding: 1px 7px; border-radius: 99px; flex-shrink: 0; }
.wf-status-pill.ok { background: var(--kf-success-bg); color: var(--kf-success-ink); border: 1px solid var(--kf-success-border); }
.wf-status-pill.warn { background: var(--kf-warn-bg); color: var(--kf-warn-ink); border: 1px solid var(--kf-warn-border); }
.wf-status-pill.err { background: var(--kf-danger-bg); color: var(--kf-danger-ink); border: 1px solid var(--kf-danger-border); }

.wf-card-meta { display: flex; align-items: center; gap: 6px; font-size: 11px; color: var(--kf-muted); }
.wf-jobs-preview { display: flex; flex-direction: column; gap: 6px; }
.wf-job-row { border: 1px solid var(--kf-border); border-radius: 6px; padding: 6px 8px; background: var(--kf-surface-soft); display: flex; flex-direction: column; gap: 4px; }
.wf-job-top { display: flex; align-items: center; gap: 6px; font-size: 11.5px; color: var(--kf-ink); flex-wrap: wrap; }
.wf-job-tag { font-size: 10px; padding: 0 5px; border-radius: 4px; background: var(--kf-surface); border: 1px solid var(--kf-border); color: var(--kf-muted); }
.wf-job-needs { font-size: 10px; color: var(--kf-primary); }
.wf-step-chips { display: flex; flex-wrap: wrap; gap: 4px; }
.wf-step-chip { display: inline-flex; align-items: center; gap: 4px; font-size: 11px; padding: 1px 6px; border-radius: 4px; background: var(--kf-surface); border: 1px solid var(--kf-border); color: var(--kf-ink-2); }
.wf-step-dot { width: 6px; height: 6px; border-radius: 50%; background: var(--dot-c); }

.wf-issues { padding: 6px 8px; border-radius: 6px; font-size: 11.5px; line-height: 1.45; }
.wf-issues.err { background: var(--kf-danger-bg); border: 1px solid var(--kf-danger-border); color: var(--kf-danger-ink); }
.wf-issues.warn { background: var(--kf-warn-bg); border: 1px solid var(--kf-warn-border); color: var(--kf-warn-ink); }

.wf-yaml-toggle { border: none; background: transparent; padding: 2px 0; display: inline-flex; align-items: center; gap: 4px; font-size: 11.5px; color: var(--kf-muted); cursor: pointer; align-self: flex-start; }
.wf-yaml-toggle:hover { color: var(--kf-ink); }
.wf-yaml-pre { margin: 0; padding: 8px; border-radius: 6px; background: var(--kf-surface-soft); border: 1px solid var(--kf-border); font-size: 11px; line-height: 1.45; max-height: 220px; overflow: auto; }
.wf-card-actions { display: flex; align-items: center; gap: 6px; padding-top: 2px; flex-wrap: wrap; }
.wf-post-apply { display: flex; align-items: center; justify-content: space-between; gap: 8px; padding: 6px 8px; border-radius: 6px; background: var(--kf-success-bg); border: 1px solid var(--kf-success-border); }
.wf-post-tip { font-size: 11px; font-weight: 600; color: var(--kf-success-ink); }
.wf-post-btns { display: flex; align-items: center; gap: 4px; }
.ai-msg-meta-row { display: flex; align-items: center; gap: 6px; margin-top: 2px; }
.ai-trace-pill { display: inline-flex; align-items: center; gap: 4px; border: 1px solid var(--kf-border); background: var(--kf-ai-badge-bg); color: var(--kf-ai-badge-ink); border-radius: 99px; padding: 1px 7px; font-size: 10.5px; cursor: pointer; transition: border-color 0.14s, opacity 0.14s; }
.ai-trace-pill:hover { border-color: var(--kf-primary-border); opacity: 0.9; }

.ai-composer-wrap { flex-shrink: 0; padding: 6px 10px 10px; background: var(--kf-surface); }
.ai-composer-box { border: 1px solid var(--kf-border); border-radius: 14px; background: var(--kf-surface-soft); padding: 9px 10px 7px; display: flex; flex-direction: column; gap: 6px; transition: border-color 0.14s, box-shadow 0.14s; }
.ai-composer-box:focus-within { border-color: var(--kf-primary-border); box-shadow: 0 0 0 2px var(--kf-primary-soft); background: var(--kf-surface); }
.ai-textarea { width: 100%; border: none; outline: none; resize: none; background: transparent; color: var(--kf-ink); font-size: 12.5px; line-height: 1.5; font-family: inherit; max-height: 120px; }
.ai-composer-foot { display: flex; align-items: center; gap: 4px; min-width: 0; }
.ai-foot-left { display: flex; align-items: center; gap: 4px; flex-shrink: 0; }
.ai-foot-spacer { flex: 1; min-width: 4px; }
.ai-foot-right { display: flex; align-items: center; gap: 4px; min-width: 0; }
.ai-ctx-chip { border: 1px solid var(--kf-border); background: var(--kf-surface); color: var(--kf-muted); font-size: 11px; height: 24px; padding: 0 7px; border-radius: 99px; display: inline-flex; align-items: center; gap: 4px; cursor: pointer; white-space: nowrap; }
.ai-ctx-chip.active { border-color: var(--kf-primary-border); background: var(--kf-primary-soft); color: var(--kf-primary); }
.ai-ctx-dot { width: 5.5px; height: 5.5px; border-radius: 50%; background: currentColor; }
.ai-ro-pill { font-size: 10.5px; color: var(--kf-warn-ink); background: var(--kf-warn-bg); border: 1px solid var(--kf-warn-border); border-radius: 99px; padding: 0 6px; height: 22px; line-height: 20px; white-space: nowrap; }
.ai-send-btn { width: 28px; height: 28px; border: none; border-radius: 99px; background: var(--kf-primary); color: var(--kf-on-primary); display: inline-flex; align-items: center; justify-content: center; cursor: pointer; flex-shrink: 0; transition: opacity 0.14s, transform 0.1s; }
.ai-send-btn:disabled { opacity: 0.35; cursor: not-allowed; }
.ai-send-btn.stop { background: var(--kf-danger-ink); color: #fff; }
</style>
