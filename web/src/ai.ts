import { reactive } from 'vue'
import { api } from './api'

export interface AiCustomHeaderMeta {
  name: string
  has_value: boolean
}

export interface AiProviderItem {
  id: string
  name: string
  kind: string
  base_url: string
  has_api_key: boolean
  default_model: string
  models: string[]
  context_window: number
  timeout_secs: number
  multi_modal: boolean
  custom_header_names: string[]
  custom_headers: AiCustomHeaderMeta[]
  created_at: string
  updated_at: string
}

export interface AiSettingsPayload {
  mode: 'api' | 'local_cli'
  active_provider_id: string
  active_model: string
  local_command: string
  local_model: string
  reasoning_effort: string
  is_admin: boolean
  env_fallback: {
    configured: boolean
    url: string
    model: string
  }
  providers: AiProviderItem[]
}

export interface LocalCliModel {
  id: string
  label: string
  effort_levels: string[] | null
}

export interface LocalCliOption {
  label: string
  command: string
  installed: boolean
  path: string | null
  default_model: string | null
  default_effort: string | null
  models: LocalCliModel[]
  effort_levels: string[]
  supports_effort: boolean
}

export interface WorkflowSummaryStep {
  name: string
  kind: string
}

export interface WorkflowSummaryJob {
  key: string
  name: string
  target: string
  server: string
  needs: string[]
  steps: WorkflowSummaryStep[]
}

export interface WorkflowSummary {
  name: string
  jobs_count: number
  steps_count: number
  inputs_count: number
  inputs: string[]
  jobs: WorkflowSummaryJob[]
}

export interface DryRunReport {
  ok: boolean
  errors: string[]
  warnings: string[]
  levels: string[][]
  job_stages: string[][]
  toolchain_report: any[]
  steps_count: number
  jobs_count: number
}

export interface AiChatSession {
  id: string
  pipeline_id: string
  project_id: string
  title: string
  provider_label: string
  model: string
  created_at: string
  updated_at: string
}

export interface AiChatMessage {
  id: string
  seq?: number
  role: 'user' | 'assistant'
  content: string
  raw_prompt?: string
  quotes?: string[]
  reasoning?: string
  workflow_yaml?: string
  workflow_summary?: WorkflowSummary | null
  dry_run?: DryRunReport | null
  trace_id?: string
  streaming?: boolean
  error?: string
  applied?: boolean
  created_at?: string
}

export interface MemberAiPref {
  provider_id: string
  model: string
  reasoning_effort: string
}

export interface EffectiveAiSelection {
  mode: 'api' | 'local_cli'
  provider_id: string
  model: string
  local_command: string
  local_model: string
  reasoning_effort: string
  provider: AiProviderItem | null
  is_env_fallback: boolean
}

function memberPrefStorageKey(): string {
  const tenant = localStorage.getItem('kf_tenant') || 'default'
  const user = localStorage.getItem('kf_username') || 'anon'
  return `kf_ai_member_pref:${tenant}:${user}`
}

export function composeQuotedPrompt(quotes: string[], text: string): string {
  const cleanQuotes = quotes.map(q => q.trim()).filter(Boolean)
  if (!cleanQuotes.length) return text
  const blocks = cleanQuotes.map(q => q.split(/\r?\n/).map(line => `> ${line}`).join('\n'))
  return `${blocks.join('\n\n')}\n\n${text}`
}

export function splitQuotedPrompt(raw: string): { quotes: string[]; text: string } {
  if (!raw || !raw.startsWith('>')) return { quotes: [], text: raw || '' }
  const lines = raw.split(/\r?\n/)
  const quotes: string[] = []
  let i = 0
  while (i < lines.length && lines[i].startsWith('>')) {
    const qLines: string[] = []
    while (i < lines.length && lines[i].startsWith('>')) {
      qLines.push(lines[i].replace(/^>\s?/, ''))
      i++
    }
    const q = qLines.join('\n').trim()
    if (q) quotes.push(q)
    if (i < lines.length && lines[i].trim() === '') i++
    else break
  }
  const rest = lines.slice(i).join('\n').trim()
  if (!quotes.length || !rest) return { quotes: [], text: raw }
  return { quotes, text: rest }
}

export interface AiProviderPreset {
  kind: string
  label: string
  baseUrl: string
  color: string
  mark: string
}

export const AI_PROVIDER_PRESETS: AiProviderPreset[] = [
  { kind: 'openai', label: 'OpenAI', baseUrl: 'https://api.openai.com', color: '#10a37f', mark: 'O' },
  { kind: 'deepseek', label: 'DeepSeek', baseUrl: 'https://api.deepseek.com', color: '#4d6bfe', mark: 'D' },
  { kind: 'gemini', label: 'Gemini', baseUrl: 'https://generativelanguage.googleapis.com/v1beta/openai', color: '#2563eb', mark: 'G' },
  { kind: 'ollama', label: 'Ollama', baseUrl: 'http://localhost:11434/v1', color: '#52525b', mark: 'L' },
  { kind: 'kunaiproxy', label: 'KunAIProxy', baseUrl: 'http://127.0.0.1:18888', color: '#4f46e5', mark: 'K' },
  { kind: 'custom', label: '自定义', baseUrl: '', color: '#7c3aed', mark: 'C' },
]

export const AI_WINDOW_STOPS: Array<{ tokens: number; label: string }> = [
  { tokens: 64_000, label: '64K' },
  { tokens: 128_000, label: '128K' },
  { tokens: 200_000, label: '200K' },
  { tokens: 256_000, label: '256K' },
  { tokens: 400_000, label: '400K' },
  { tokens: 512_000, label: '512K' },
  { tokens: 1_000_000, label: '1M' },
]

export type BrandKind = 'openai' | 'anthropic' | 'antigravity' | 'gemini' | 'deepseek' | 'ollama' | 'custom'

export function resolveBrandFromCommand(command: string): BrandKind {
  const first = (command || '').trim().split(/\s+/)[0] || ''
  const base = first.split(/[\\/]/).pop() || first
  const prog = base.replace(/\.(exe|cmd)$/i, '').toLowerCase()
  switch (prog) {
    case 'codex':
    case 'openai':
      return 'openai'
    case 'claude':
    case 'anthropic':
      return 'anthropic'
    case 'agy':
    case 'antigravity':
      return 'antigravity'
    case 'gemini':
    case 'google':
      return 'gemini'
    case 'deepseek':
      return 'deepseek'
    case 'ollama':
      return 'ollama'
    default:
      return 'custom'
  }
}

function brandFromKind(kind: string): BrandKind {
  switch ((kind || '').trim().toLowerCase()) {
    case 'openai':
    case 'open-ai':
    case 'azure':
    case 'azure-openai':
    case 'openai-compatible':
      return 'openai'
    case 'anthropic':
    case 'claude':
      return 'anthropic'
    case 'antigravity':
    case 'agy':
      return 'antigravity'
    case 'gemini':
    case 'google':
    case 'googlegemini':
    case 'google-gemini':
      return 'gemini'
    case 'deepseek':
      return 'deepseek'
    case 'ollama':
      return 'ollama'
    default:
      return 'custom'
  }
}

function brandFromBaseUrl(baseUrl: string): BrandKind | null {
  const url = (baseUrl || '').trim().toLowerCase()
  if (!url) return null
  if (url.includes('deepseek')) return 'deepseek'
  if (url.includes('anthropic.com') || url.includes('claude.ai')) return 'anthropic'
  if (url.includes('googleapis.com') || url.includes('gemini')) return 'gemini'
  if (url.includes(':11434') || url.includes('ollama')) return 'ollama'
  if (url.includes('openai.com') || url.includes('openai.azure.com')) return 'openai'
  return null
}

function brandFromModel(model: string): BrandKind | null {
  const m = (model || '').trim().toLowerCase()
  if (!m) return null
  if (m.includes('deepseek')) return 'deepseek'
  if (m.includes('claude')) return 'anthropic'
  if (m.includes('gemini')) return 'gemini'
  if (
    m.includes('gpt-') || m.includes('chatgpt') ||
    m === 'o1' || m.startsWith('o1-') ||
    m === 'o3' || m.startsWith('o3-') ||
    m === 'o4' || m.startsWith('o4-')
  ) {
    return 'openai'
  }
  return null
}

function brandFromName(name: string): BrandKind | null {
  const n = (name || '').trim().toLowerCase()
  if (!n) return null
  if (n.includes('openai') || n.includes('codex')) return 'openai'
  if (n.includes('claude') || n.includes('anthropic')) return 'anthropic'
  if (n.includes('antigravity')) return 'antigravity'
  if (n.includes('gemini') || n.includes('google')) return 'gemini'
  if (n.includes('deepseek')) return 'deepseek'
  if (n.includes('ollama')) return 'ollama'
  return null
}

export function resolveBrandFromProvider(
  kind?: string,
  name?: string,
  baseUrl?: string,
  models?: string[],
): BrandKind {
  const kindNorm = (kind || '').trim().toLowerCase()
  if (kindNorm === 'custom' || kindNorm === 'kunaiproxy') return 'custom'
  const kindBrand = brandFromKind(kindNorm)
  if (kindBrand !== 'custom' && kindBrand !== 'openai') return kindBrand
  const byUrl = brandFromBaseUrl(baseUrl || '')
  if (byUrl) return byUrl
  const hasBaseUrl = !!(baseUrl || '').trim()
  const genericOpenAiName = (name || '').trim().toLowerCase() === 'openai'
  if (!(hasBaseUrl && genericOpenAiName)) {
    const byName = brandFromName(name || '')
    if (byName) return byName
  }
  for (const m of models || []) {
    const byModel = brandFromModel(m)
    if (byModel) return byModel
  }
  const byNameFallback = brandFromName(name || '')
  if (byNameFallback) return byNameFallback
  if (['openai', 'openai-compatible', 'azure', 'azure-openai', 'open-ai'].includes(kindNorm) && !hasBaseUrl) {
    return 'openai'
  }
  return 'custom'
}

const EFFORT_ORDER = ['low', 'medium', 'high', 'xhigh', 'max'] as const

export function effortShortLabel(level?: string | null): string {
  switch ((level || '').trim().toLowerCase()) {
    case 'low': return '低'
    case 'medium': return '中'
    case 'high': return '高'
    case 'xhigh': return '极高'
    case 'max': return '最大'
    default: return '默认'
  }
}

export function clampEffortLevel(raw: string, allowed: string[]): string {
  const val = (raw || '').trim().toLowerCase()
  if (!val || !allowed.length) return ''
  if (allowed.includes(val)) return val
  const rank = (l: string) => {
    const idx = EFFORT_ORDER.indexOf(l as any)
    return idx >= 0 ? idx : 999
  }
  const reqRank = rank(val)
  const lower = allowed.filter(l => rank(l) <= reqRank).sort((a, b) => rank(b) - rank(a))
  if (lower.length) return lower[0]
  return [...allowed].sort((a, b) => rank(a) - rank(b))[0] || ''
}

export function getPresetMeta(kind?: string, name?: string, baseUrl?: string): AiProviderPreset {
  const k = (kind || '').toLowerCase()
  const n = (name || '').toLowerCase()
  const u = (baseUrl || '').toLowerCase()
  const exact = AI_PROVIDER_PRESETS.find(p => p.kind === k)
  if (exact && k !== 'custom') return exact
  if (n.includes('deepseek') || u.includes('deepseek')) return AI_PROVIDER_PRESETS[1]
  if (n.includes('gemini') || u.includes('generativelanguage')) return AI_PROVIDER_PRESETS[2]
  if (n.includes('ollama') || u.includes(':11434')) return AI_PROVIDER_PRESETS[3]
  if (n.includes('kunaiproxy') || u.includes(':18888')) return AI_PROVIDER_PRESETS[4]
  if (n.includes('openai') || u.includes('api.openai.com')) return AI_PROVIDER_PRESETS[0]
  return AI_PROVIDER_PRESETS[5]
}

export function isLocalBaseUrl(url: string): boolean {
  try {
    const parsed = new URL(url.trim())
    const host = parsed.hostname.toLowerCase()
    return host === 'localhost' || host === '127.0.0.1' || host === '::1' || host === '[::1]'
  } catch {
    return false
  }
}

export function sanitizeEndpointLabel(url: string): string {
  const clean = (url || '').trim().split(/[?#]/)[0]
  if (!clean) return '默认服务地址'
  const idx = clean.lastIndexOf('@')
  return idx >= 0 ? clean.slice(idx + 1) : clean
}

export function formatWindowCompact(tokens: number): string {
  if (!tokens || tokens <= 0) return '128K'
  if (tokens >= 1_000_000) {
    const m = tokens / 1_000_000
    return Number.isInteger(m) ? `${m}M` : `${m.toFixed(1)}M`
  }
  if (tokens >= 1_000) {
    const k = Math.round(tokens / 1_000)
    return `${k}K`
  }
  return String(tokens)
}

export const aiState = reactive({
  loaded: false,
  loading: false,
  cliLoading: false,
  cliEnriched: false,
  settings: null as AiSettingsPayload | null,
  localClis: [] as LocalCliOption[],
  memberPref: null as MemberAiPref | null,
})

export function loadMemberAiPref(): MemberAiPref | null {
  try {
    const raw = localStorage.getItem(memberPrefStorageKey())
    if (!raw) {
      aiState.memberPref = null
      return null
    }
    const parsed = JSON.parse(raw)
    aiState.memberPref = {
      provider_id: String(parsed?.provider_id || ''),
      model: String(parsed?.model || ''),
      reasoning_effort: String(parsed?.reasoning_effort || ''),
    }
    return aiState.memberPref
  } catch {
    aiState.memberPref = null
    return null
  }
}

export function setMemberAiPref(patch: Partial<MemberAiPref>): MemberAiPref {
  const base = aiState.memberPref || loadMemberAiPref() || {
    provider_id: '',
    model: '',
    reasoning_effort: '',
  }
  const next: MemberAiPref = {
    provider_id: patch.provider_id !== undefined ? patch.provider_id : base.provider_id,
    model: patch.model !== undefined ? patch.model : base.model,
    reasoning_effort: patch.reasoning_effort !== undefined ? patch.reasoning_effort : base.reasoning_effort,
  }
  aiState.memberPref = next
  try {
    localStorage.setItem(memberPrefStorageKey(), JSON.stringify(next))
  } catch { /* ignore */ }
  return next
}

export function resolveEffectiveAiSelection(): EffectiveAiSelection | null {
  const s = aiState.settings
  if (!s) return null
  if (s.is_admin) {
    if (s.mode === 'local_cli' && s.local_command) {
      return {
        mode: 'local_cli',
        provider_id: '',
        model: s.local_model || '',
        local_command: s.local_command,
        local_model: s.local_model || '',
        reasoning_effort: s.reasoning_effort || '',
        provider: null,
        is_env_fallback: false,
      }
    }
    const p = s.providers.find(x => x.id === s.active_provider_id) || s.providers[0] || null
    const model = p
      ? ((s.active_provider_id === p.id && s.active_model) || p.default_model || p.models[0] || '')
      : (s.env_fallback?.model || '')
    return {
      mode: 'api',
      provider_id: p?.id || '',
      model,
      local_command: '',
      local_model: '',
      reasoning_effort: s.reasoning_effort || '',
      provider: p,
      is_env_fallback: !p && !!s.env_fallback?.configured,
    }
  }
  const pref = aiState.memberPref
  const p = (pref?.provider_id && s.providers.find(x => x.id === pref.provider_id))
    || s.providers.find(x => x.id === s.active_provider_id)
    || s.providers[0]
    || null
  const model = p
    ? ((pref?.provider_id === p.id && pref.model)
      || (s.active_provider_id === p.id && s.active_model)
      || p.default_model
      || p.models[0]
      || '')
    : (s.env_fallback?.model || '')
  return {
    mode: 'api',
    provider_id: p?.id || '',
    model,
    local_command: '',
    local_model: '',
    reasoning_effort: (pref && pref.reasoning_effort !== undefined ? pref.reasoning_effort : '') || s.reasoning_effort || '',
    provider: p,
    is_env_fallback: !p && !!s.env_fallback?.configured,
  }
}

export function activeAiLabel(): string {
  const eff = resolveEffectiveAiSelection()
  if (!eff) return '未配置模型'
  if (eff.mode === 'local_cli' && eff.local_command) {
    const cli = aiState.localClis.find(c => c.command === eff.local_command)
    const label = cli?.label || eff.local_command
    return `${label} · ${eff.local_model || '默认模型'}`
  }
  if (eff.provider) {
    return `${eff.provider.name} · ${eff.model || '未选模型'}`
  }
  if (eff.is_env_fallback) {
    return `KunAIProxy (默认) · ${eff.model || '自动检测'}`
  }
  return '未配置模型'
}

export async function loadAiSettings(): Promise<AiSettingsPayload | null> {
  aiState.loading = true
  try {
    const data = await api.get('/ai/settings') as AiSettingsPayload
    aiState.settings = data
    if (!data.is_admin) loadMemberAiPref()
    aiState.loaded = true
    return data
  } finally {
    aiState.loading = false
  }
}

export async function loadLocalClis(enrich = false): Promise<LocalCliOption[]> {
  if (!aiState.settings?.is_admin) {
    aiState.localClis = []
    return []
  }
  aiState.cliLoading = true
  try {
    const res = await api.get('/ai/local-clis', enrich ? { enrich: '1' } : undefined)
    aiState.localClis = Array.isArray(res?.items) ? res.items : []
    if (enrich) aiState.cliEnriched = true
    return aiState.localClis
  } catch {
    return aiState.localClis
  } finally {
    aiState.cliLoading = false
  }
}

export interface StreamHandlers {
  onMeta?: (data: any) => void
  onReasoning?: (text: string) => void
  onDelta?: (text: string) => void
  onDone?: (data: any) => void
  onError?: (err: string) => void
}

export interface WorkflowChatPayload {
  session_id?: string
  pipeline_id?: string
  project_id?: string
  workflow_name?: string
  current_yaml?: string
  include_context?: boolean
  message: string
  mode?: 'api' | 'local_cli'
  provider_id?: string
  model?: string
  local_command?: string
  local_model?: string
  reasoning_effort?: string
}

export async function streamWorkflowChat(
  body: WorkflowChatPayload,
  handlers: StreamHandlers,
  signal?: AbortSignal,
): Promise<void> {
  const token = localStorage.getItem('kf_token') || ''
  const resp = await fetch('/api/ai/workflow/chat', {
    method: 'POST',
    headers: {
      'Content-Type': 'application/json',
      Accept: 'text/event-stream',
      ...(token ? { Authorization: `Bearer ${token}` } : {}),
    },
    body: JSON.stringify(body),
    signal,
  })
  if (!resp.ok) {
    let msg = `请求失败（HTTP ${resp.status}）`
    try {
      const errJson = await resp.json()
      if (errJson?.error) msg = errJson.error
    } catch { /* ignore */ }
    if (resp.status === 401) {
      localStorage.removeItem('kf_token')
      if (!location.hash.includes('/login')) location.hash = '#/login'
    }
    throw new Error(msg)
  }
  const reader = resp.body?.getReader()
  if (!reader) throw new Error('浏览器不支持流式响应读取')

  const decoder = new TextDecoder()
  let buffer = ''

  const dispatch = (rawEvent: string) => {
    const lines = rawEvent.split(/\r?\n/)
    let eventName = 'message'
    const dataLines: string[] = []
    for (const line of lines) {
      if (line.startsWith('event:')) eventName = line.slice(6).trim()
      else if (line.startsWith('data:')) dataLines.push(line.slice(5).trimStart())
    }
    if (!dataLines.length) return
    const rawData = dataLines.join('\n')
    let parsed: any = null
    try { parsed = JSON.parse(rawData) } catch { parsed = { text: rawData } }
    if (eventName === 'meta') handlers.onMeta?.(parsed)
    else if (eventName === 'reasoning') handlers.onReasoning?.(parsed?.text || '')
    else if (eventName === 'delta') handlers.onDelta?.(parsed?.text || '')
    else if (eventName === 'done') handlers.onDone?.(parsed)
    else if (eventName === 'error') handlers.onError?.(parsed?.error || 'AI 生成失败')
  }

  while (true) {
    const { value, done } = await reader.read()
    if (done) break
    buffer += decoder.decode(value, { stream: true })
    let sep = buffer.match(/\r?\n\r?\n/)
    while (sep && sep.index !== undefined) {
      const chunk = buffer.slice(0, sep.index)
      buffer = buffer.slice(sep.index + sep[0].length)
      if (chunk.trim()) dispatch(chunk)
      sep = buffer.match(/\r?\n\r?\n/)
    }
  }
  buffer += decoder.decode()
  if (buffer.trim()) dispatch(buffer)
}

function escapeHtml(raw: string): string {
  return raw
    .replace(/&/g, '&amp;')
    .replace(/</g, '&lt;')
    .replace(/>/g, '&gt;')
    .replace(/"/g, '&quot;')
    .replace(/'/g, '&#39;')
}

function formatInlineMd(escaped: string): string {
  return escaped
    .replace(/`([^`\n]+)`/g, '<code class="ai-inline-code">$1</code>')
    .replace(/\*\*([^*]+)\*\*/g, '<strong>$1</strong>')
    .replace(/\*([^*\n]+)\*/g, '<em>$1</em>')
}

export function renderSafeMarkdown(raw: string, stripWorkflowYaml = false): string {
  if (!raw) return ''
  const parts: string[] = []
  const fenceRe = /```([a-zA-Z0-9_-]*)\r?\n([\s\S]*?)```/g
  let lastIndex = 0
  let match: RegExpExecArray | null
  while ((match = fenceRe.exec(raw)) !== null) {
    const before = raw.slice(lastIndex, match.index)
    if (before.trim()) parts.push(renderProseBlock(before))
    const lang = (match[1] || '').toLowerCase()
    const code = match[2] || ''
    const isWf = (lang === 'yaml' || lang === 'yml' || lang === '') &&
      (code.startsWith('jobs:') || code.includes('\njobs:') || code.startsWith('steps:') || code.includes('\nsteps:'))
    if (!(stripWorkflowYaml && isWf)) {
      const langLabel = lang ? escapeHtml(lang) : 'code'
      parts.push(`<div class="ai-code-wrap"><div class="ai-code-head"><span class="ai-code-lang">${langLabel}</span><button type="button" class="ai-code-copy-btn" data-copy-code="1">复制</button></div><pre class="ai-code-block"><code>${escapeHtml(code.trimEnd())}</code></pre></div>`)
    }
    lastIndex = fenceRe.lastIndex
  }
  const tail = raw.slice(lastIndex)
  if (tail.trim()) {
    // Handle an open/in-progress fenced block during streaming cleanly
    const openIdx = tail.indexOf('```')
    if (openIdx >= 0) {
      const prose = tail.slice(0, openIdx)
      if (prose.trim()) parts.push(renderProseBlock(prose))
      const after = tail.slice(openIdx + 3)
      const nl = after.indexOf('\n')
      if (nl >= 0) {
        const lang = after.slice(0, nl).trim().toLowerCase()
        const code = after.slice(nl + 1)
        const isWf = (lang === 'yaml' || lang === 'yml') && (code.includes('jobs:') || code.includes('steps:') || code.includes('name:'))
        if (stripWorkflowYaml && isWf) {
          parts.push(`<div class="ai-yaml-streaming">正在生成工作流 YAML 配置…</div>`)
        } else {
          parts.push(`<pre class="ai-code-block">${lang ? `<span class="ai-code-lang">${escapeHtml(lang)}</span>` : ''}<code>${escapeHtml(code)}</code></pre>`)
        }
      }
    } else {
      parts.push(renderProseBlock(tail))
    }
  }
  return parts.join('')
}

function renderProseBlock(text: string): string {
  const lines = text.split(/\r?\n/)
  const html: string[] = []
  let inUl = false
  let inOl = false
  const closeLists = () => {
    if (inUl) { html.push('</ul>'); inUl = false }
    if (inOl) { html.push('</ol>'); inOl = false }
  }
  for (const line of lines) {
    const t = line.trim()
    if (!t) {
      closeLists()
      continue
    }
    const hMatch = t.match(/^(#{1,4})\s+(.+)$/)
    if (hMatch) {
      closeLists()
      const lv = Math.min(hMatch[1].length + 1, 5)
      html.push(`<h${lv} class="ai-md-h">${formatInlineMd(escapeHtml(hMatch[2]))}</h${lv}>`)
      continue
    }
    const ulMatch = t.match(/^[-*]\s+(.+)$/)
    if (ulMatch) {
      if (inOl) { html.push('</ol>'); inOl = false }
      if (!inUl) { html.push('<ul class="ai-md-list">'); inUl = true }
      html.push(`<li>${formatInlineMd(escapeHtml(ulMatch[1]))}</li>`)
      continue
    }
    const olMatch = t.match(/^\d+\.\s+(.+)$/)
    if (olMatch) {
      if (inUl) { html.push('</ul>'); inUl = false }
      if (!inOl) { html.push('<ol class="ai-md-list">'); inOl = true }
      html.push(`<li>${formatInlineMd(escapeHtml(olMatch[1]))}</li>`)
      continue
    }
    closeLists()
    html.push(`<p class="ai-md-p">${formatInlineMd(escapeHtml(line))}</p>`)
  }
  closeLists()
  return html.join('')
}
