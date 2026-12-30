<script setup lang="ts">
import { computed, h, nextTick, onBeforeUnmount, onMounted, reactive, ref, watch } from 'vue'
import { useRoute, useRouter, onBeforeRouteLeave } from 'vue-router'
import { useDialog, useMessage, type DropdownOption } from 'naive-ui'
import {
  ArrowLeft, Undo2, Redo2, Sun, Moon, Palette, Play, Save,
  PanelLeftClose, PanelLeftOpen, PanelRightClose, PanelRightOpen,
  ZoomIn, ZoomOut, Maximize2, HelpCircle, ChevronDown, ChevronRight,
  Check, AlertTriangle, Plus, X, ArrowUp, ArrowDown, Copy, GripVertical, RotateCcw, Sparkles
} from 'lucide-vue-next'

import KfContextMenu, { type CtxItem } from '@/components/common/KfContextMenu.vue'
import RunWorkflowModal from '@/components/flow/RunWorkflowModal.vue'
import FlowAiAssistant from '@/components/flow/FlowAiAssistant.vue'
import { fromBackendSteps, newStep, toBackendSteps, type FlowStepModel } from '@/flowTypes'
import { api, errMsg } from '@/api'
import { branchOptionsFrom } from '@/branch'
import { confirmDialog } from '@/confirm'
import { createYamlEditor, type YamlEditorHandle } from '@/monaco'
import { uiPrefs, toggleTheme, setStyle, UI_STYLE_OPTIONS, type UiStyle } from '@/store'

interface JobModel {
  id: string
  key: string
  name: string
  target: string
  target_server: string
  needs: string[]
  steps: FlowStepModel[]
  toolchain?: Record<string, any>
  env?: Record<string, any>
  artifacts?: string[]
  checkout?: boolean
  checkout_mode?: 'server' | 'node'
}

interface InputModel {
  key: string
  label: string
  type: 'text' | 'textarea' | 'number' | 'boolean' | 'choice'
  widget: 'select' | 'radio'
  optionsText: string
  default: string
  required: boolean
  placeholder: string
  help: string
}

interface NodeMeta {
  label: string
  group: '构建' | '测试' | '部署' | '门禁'
  color: string
  bg: string
  border: string
  defaultCmd: string
}

const NODE_META: Record<string, NodeMeta> = {
  shell: { label: 'Shell 命令', group: '构建', color: 'var(--kf-node-build)', bg: 'transparent', border: 'var(--kf-border)', defaultCmd: 'bash build.sh' },
  upload: { label: '上传产物', group: '构建', color: 'var(--kf-node-build)', bg: 'transparent', border: 'var(--kf-border)', defaultCmd: 'dist/*' },
  run_tests: { label: 'API 用例测试', group: '测试', color: 'var(--kf-node-test)', bg: 'transparent', border: 'var(--kf-border)', defaultCmd: 'http://127.0.0.1:8080' },
  ai_api_test: { label: 'AI 接口测试', group: '测试', color: 'var(--kf-node-test)', bg: 'transparent', border: 'var(--kf-border)', defaultCmd: 'openapi.yaml' },
  ui_test: { label: 'UI 自动化', group: '测试', color: 'var(--kf-node-test)', bg: 'transparent', border: 'var(--kf-border)', defaultCmd: 'tests/e2e.spec.ts' },
  deploy: { label: '部署脚本', group: '部署', color: 'var(--kf-node-deploy)', bg: 'transparent', border: 'var(--kf-border)', defaultCmd: 'bash deploy.sh' },
  health_check: { label: '健康检查', group: '部署', color: 'var(--kf-node-deploy)', bg: 'transparent', border: 'var(--kf-border)', defaultCmd: 'http://127.0.0.1:8080/healthz' },
  remote_action: { label: '探针插件 / 预授权动作', group: '部署', color: 'var(--kf-node-deploy)', bg: 'transparent', border: 'var(--kf-border)', defaultCmd: 'restart_service' },
  approval: { label: '人工审批', group: '门禁', color: 'var(--kf-node-gate)', bg: 'transparent', border: 'var(--kf-border)', defaultCmd: '等待负责人放行' },
}

const PALETTE_GROUPS: Array<'构建' | '测试' | '部署' | '门禁'> = ['构建', '测试', '部署', '门禁']

const router = useRouter()
const route = useRoute()
const message = useMessage()
const dialog = useDialog()

// 基础数据列表
const pipelines = ref<any[]>([])
const projects = ref<any[]>([])
const creds = ref<any[]>([])
const members = ref<any[]>([])
const servers = ref<any[]>([])
const customTypes = ref<any[]>([])
const detectedByTool = ref<Record<string, string[]>>({})
const localProbe = ref<Record<string, string>>({})
const serverOs = ref('linux')
const serverHasPwsh = ref(false)

// 编辑器核心状态
const editId = ref<string | null>(null)
const mode = ref<'canvas' | 'yaml'>('canvas')
const saving = ref(false)
const savedFingerprint = ref('')
const readyForDirty = ref(false)

function editableFingerprint(): string {
  return JSON.stringify({
    name: form.name,
    project_id: form.project_id,
    default_branch: form.default_branch,
    trigger: form.trigger,
    target: form.target,
    target_server: form.target_server,
    jdk: form.jdk,
    maven: form.maven,
    node: form.node,
    rust: form.rust,
    go: form.go,
    customTc: form.customTc,
    envRows: form.envRows,
    artifacts: form.artifacts,
    enabled: form.enabled,
    repo_workflow_path: form.repo_workflow_path,
    concurrency_mode: form.concurrency_mode,
    concurrency_group: form.concurrency_group,
    webhook_branches: form.webhook_branches,
    inputs: form.inputs,
    jobs: jobs.value.map(j => ({
      key: j.key,
      name: j.name,
      target: j.target,
      target_server: j.target_server,
      needs: j.needs,
      toolchain: j.toolchain,
      env: j.env,
      artifacts: j.artifacts,
      checkout: j.checkout,
      checkout_mode: j.checkout_mode,
      steps: j.steps.map(({ position: _pos, ...rest }) => rest),
    })),
  })
}

function markCleanSnapshot() {
  savedFingerprint.value = editableFingerprint()
}

const dirty = computed(() => readyForDirty.value && editableFingerprint() !== savedFingerprint.value)

const paletteCollapsed = ref(false)
const inspectorCollapsed = ref(false)
const rightPaneMode = ref<'inspector' | 'ai'>('inspector')
const storedAiWidth = Number(localStorage.getItem('kf_ai_dock_w'))
const aiPaneWidth = ref(Number.isFinite(storedAiWidth) && storedAiWidth >= 360 && storedAiWidth <= 640 ? storedAiWidth : 420)
let aiResizeCleanup: (() => void) | null = null

function toggleAiAssistant() {
  if (!inspectorCollapsed.value && rightPaneMode.value === 'ai') {
    if (mode.value === 'canvas') {
      rightPaneMode.value = 'inspector'
    } else {
      inspectorCollapsed.value = true
    }
  } else {
    rightPaneMode.value = 'ai'
    inspectorCollapsed.value = false
  }
  nextTick(() => {
    scheduleDrawDag()
    yamlEditor?.layout()
  })
}

function openAiAssistant() {
  rightPaneMode.value = 'ai'
  inspectorCollapsed.value = false
  nextTick(() => {
    scheduleDrawDag()
    yamlEditor?.layout()
  })
}

const showEmptyCanvasAiCta = computed(() =>
  mode.value === 'canvas' &&
  !editId.value &&
  !dirty.value &&
  !(!inspectorCollapsed.value && rightPaneMode.value === 'ai')
)

watch(() => [uiPrefs.theme, uiPrefs.style] as const, ([t, s]) => {
  yamlEditor?.setTheme(t === 'dark', s)
})

function closeAiAssistant() {
  if (mode.value === 'canvas') {
    rightPaneMode.value = 'inspector'
  } else {
    inspectorCollapsed.value = true
  }
  nextTick(() => {
    scheduleDrawDag()
    yamlEditor?.layout()
  })
}

function toggleRightPaneCollapse() {
  inspectorCollapsed.value = !inspectorCollapsed.value
  nextTick(() => {
    scheduleDrawDag()
    yamlEditor?.layout()
  })
}

function startAiResize(e: MouseEvent) {
  e.preventDefault()
  const startX = e.clientX
  const startW = aiPaneWidth.value
  const onMove = (ev: MouseEvent) => {
    const next = Math.max(360, Math.min(640, startW + (startX - ev.clientX)))
    aiPaneWidth.value = next
  }
  const onUp = () => {
    localStorage.setItem('kf_ai_dock_w', String(aiPaneWidth.value))
    window.removeEventListener('mousemove', onMove)
    window.removeEventListener('mouseup', onUp)
    aiResizeCleanup = null
    scheduleDrawDag()
    yamlEditor?.layout()
  }
  window.addEventListener('mousemove', onMove)
  window.addEventListener('mouseup', onUp)
  aiResizeCleanup = onUp
}

async function getLiveWorkflowYaml(): Promise<string> {
  if (mode.value === 'yaml' && yamlText.value.trim()) {
    return yamlText.value
  }
  const hasJobMeta = jobs.value.length > 1 || jobs.value.some(j => j.checkout !== undefined || j.checkout_mode !== undefined)
  if (hasJobMeta) {
    const payloadJobs = jobs.value.map((j, i) => ({
      key: j.key || `job_${i + 1}`,
      name: j.name || j.key || `job_${i + 1}`,
      target: j.target || form.target || 'local',
      target_server: j.target_server || '',
      needs: j.needs || [],
      toolchain: { ...tcFromForm(), ...cleanJobTc(j.toolchain) },
      env: j.env || envObjFromForm(),
      artifacts: j.artifacts || form.artifacts,
      steps: serializeJobSteps(j.steps),
      ...(j.checkout !== undefined ? { checkout: j.checkout } : {}),
      ...(j.checkout_mode ? { checkout_mode: j.checkout_mode } : {}),
    }))
    const r = await api.post('/workflows/jobs-to-yaml', { name: form.name || 'workflow', jobs: payloadJobs, inputs: inputsToBackend(form.inputs) })
    return r.yaml || ''
  }
  const single = jobs.value[0]
  const r = await api.post('/workflows/json-to-yaml', {
    name: form.name || 'workflow',
    steps: serializeJobSteps(single?.steps || []),
    toolchain: tcFromForm(),
    env: envObjFromForm(),
    artifacts: form.artifacts,
    target: single?.target || form.target,
    inputs: inputsToBackend(form.inputs),
  })
  return r.yaml || ''
}

async function onApplyAiYaml(yaml: string) {
  if (isReadOnly.value) {
    message.warning('当前处于「仓库 YAML 只读绑定」模式，请先解锁或解绑后再应用')
    return
  }
  pushUndoSnapshot()
  yamlText.value = yaml
  yamlEditor?.setValue(yaml)
  const ok = await applyYaml(true)
  if (ok) {
    // 单分支且 AI 生成了 jobs 格式时，把分支上的 toolchain/env/artifacts 同步到全局表单
    if (jobs.value.length === 1) {
      const only = jobs.value[0]
      if (only.toolchain && Object.keys(only.toolchain).length) {
        form.jdk = only.toolchain.jdk || null
        form.maven = only.toolchain.maven || null
        form.node = only.toolchain.node || null
        form.rust = only.toolchain.rust || null
        form.go = only.toolchain.go || null
        const ctc: Record<string, string> = {}
        for (const [k, v] of Object.entries(only.toolchain)) {
          if (!['jdk', 'maven', 'node', 'rust', 'go'].includes(k) && v) ctc[k] = String(v)
        }
        form.customTc = ctc
      }
      if (only.env && Object.keys(only.env).length) {
        form.envRows = Object.entries(only.env).map(([k, v]) =>
          String(v).startsWith('cred:') ? { key: k, source: 'cred', value: String(v).slice(5) } : { key: k, source: 'plain', value: String(v) }
        )
      }
      if (Array.isArray(only.artifacts) && only.artifacts.length) {
        form.artifacts = [...only.artifacts]
      }
    }
    const nameMatch = yaml.match(/^name:\s*['"]?([^\r\n'"]+)['"]?/m)
    if (nameMatch?.[1]?.trim() && (!form.name.trim() || form.name.trim() === '新建工作流')) {
      form.name = nameMatch[1].trim()
    }
    await nextTick()
    scheduleDrawDag()
    fitCanvasToView(true)
  } else {
    undoStack.value.pop()
  }
}

const varTrayOpen = ref(false)
const execCtrlOpen = ref(false)
const canvasScale = ref(1)
const canvasPaneRef = ref<HTMLElement | null>(null)
const isPanning = ref(false)
const spaceHeld = ref(false)
let panStart = { x: 0, y: 0, sl: 0, st: 0 }
const repoReadOnly = ref(true)
const inspectorTab = ref<'global' | 'job' | 'step'>('step')
const selectedJobId = ref<string>('')
const selectedStepId = ref<string>('')
const lastFocusedField = ref<'cmd' | 'if' | 'upload_local' | 'upload_remote' | string>('cmd')

const inspectorContextLabel = computed(() => {
  if (inspectorTab.value === 'global') return '工作流全局'
  if (inspectorTab.value === 'job') return selectedJob.value ? selectedJob.value.name : '未选择分支'
  if (selectedJob.value && selectedStep.value) return `${selectedJob.value.name} / ${selectedStep.value.name || '未命名步骤'}`
  return '未选择步骤'
})
const execCtrlSummary = computed(() => {
  const s = selectedStep.value
  if (!s) return ''
  const parts: string[] = []
  if (isStepDisabled(s)) parts.push('已禁用')
  else if (s.if_expr) parts.push('含 if')
  if (s.timeout_secs) parts.push(`${s.timeout_secs}s`)
  if (s.retries) parts.push(`重试 ${s.retries}`)
  if (s.continue_on_error) parts.push('容错')
  return parts.length ? parts.join(' · ') : '默认'
})

function onCanvasWheel(e: WheelEvent) {
  if (!(e.ctrlKey || e.metaKey)) return
  e.preventDefault()
  zoomCanvas(e.deltaY < 0 ? 0.08 : -0.08)
}
function onCanvasPointerDown(e: MouseEvent) {
  const pane = canvasPaneRef.value
  if (!pane) return
  if (e.button === 1 || (e.button === 0 && spaceHeld.value)) {
    e.preventDefault()
    isPanning.value = true
    panStart = { x: e.clientX, y: e.clientY, sl: pane.scrollLeft, st: pane.scrollTop }
    window.addEventListener('mousemove', onCanvasPanMove)
    window.addEventListener('mouseup', onCanvasPanUp)
  }
}
function onCanvasPanMove(e: MouseEvent) {
  const pane = canvasPaneRef.value
  if (!pane || !isPanning.value) return
  pane.scrollLeft = panStart.sl - (e.clientX - panStart.x)
  pane.scrollTop = panStart.st - (e.clientY - panStart.y)
}
function onCanvasPanUp() {
  isPanning.value = false
  window.removeEventListener('mousemove', onCanvasPanMove)
  window.removeEventListener('mouseup', onCanvasPanUp)
}
function onSpaceKeyDown(e: KeyboardEvent) {
  const tag = (e.target as HTMLElement | null)?.tagName
  if (e.code === 'Space' && tag !== 'INPUT' && tag !== 'TEXTAREA' && !spaceHeld.value) {
    spaceHeld.value = true
  }
}
function onSpaceKeyUp(e: KeyboardEvent) {
  if (e.code === 'Space') spaceHeld.value = false
}

const stepSupportsVars = computed(() =>
  !!selectedStep.value && ['shell', 'deploy', 'health_check', 'run_tests', 'ai_api_test', 'ui_test', 'upload'].includes(selectedStep.value.kind)
)

const styleDropdownOptions = computed<DropdownOption[]>(() =>
  UI_STYLE_OPTIONS.map(opt => ({
    key: opt.key,
    label: () => h('div', { class: 'style-opt' }, [
      h('span', { class: 'style-swatch', style: { background: opt.sider, borderColor: 'rgba(148,163,184,0.35)' } }, [
        h('span', { class: 'style-swatch-dot', style: { background: opt.primary } })
      ]),
      h('div', { class: 'style-opt-meta' }, [
        h('div', { class: 'style-opt-title' }, opt.label),
        h('div', { class: 'style-opt-desc' }, opt.desc)
      ]),
      uiPrefs.style === opt.key ? h(Check, { size: 14, strokeWidth: 2.4, style: { color: 'var(--kf-primary)', flexShrink: 0 } }) : null
    ])
  }))
)
function onSelectStyle(k: string) {
  setStyle(k as UiStyle)
}
function zoomCanvas(delta: number) {
  const next = Math.round((canvasScale.value + delta) * 100) / 100
  canvasScale.value = Math.max(0.55, Math.min(1.3, next))
}
function fitCanvasToView(onlyIfOverflow = false) {
  const pane = canvasPaneRef.value
  const wrap = stageWrapRef.value
  if (!pane || !wrap) return
  const availW = Math.max(300, pane.clientWidth - 40)
  const naturalW = Math.max(wrap.scrollWidth, 1)
  if (onlyIfOverflow && naturalW <= availW) return
  const fit = Math.floor((availW / naturalW) * 100) / 100
  canvasScale.value = Math.max(0.65, Math.min(1, fit))
}

// 工作流全局表单
const form = reactive({
  name: '新建工作流',
  project_id: '' as string,
  default_branch: 'main',
  trigger: 'manual',
  target: 'local',
  target_server: '',
  jdk: null as string | null,
  maven: null as string | null,
  node: null as string | null,
  rust: null as string | null,
  go: null as string | null,
  customTc: {} as Record<string, string>,
  envRows: [] as Array<{ key: string; source: 'plain' | 'cred'; value: string }>,
  artifacts: [] as string[],
  enabled: true,
  repo_workflow_path: '',
  concurrency_mode: 'allow' as 'allow' | 'cancel_previous' | 'queue_exclusive',
  concurrency_group: '',
  webhook_branches: '',
  inputs: [] as InputModel[],
})

const inputTypeOptions = [
  { label: '单行文本 (text)', value: 'text' },
  { label: '多行文本 (textarea)', value: 'textarea' },
  { label: '数字 (number)', value: 'number' },
  { label: '布尔 (boolean)', value: 'boolean' },
  { label: '单选 (choice)', value: 'choice' },
]
const inputsExprHint = '${inputs.KEY}'
const inputsCondHint = 'inputs.KEY'
function inputChoiceOptions(inp: InputModel) {
  return inp.optionsText.split('\n').map(s => s.trim()).filter(Boolean).map(o => ({ label: o, value: o }))
}
function addTriggerInput() {
  form.inputs.push({ key: '', label: '', type: 'text', widget: 'select', optionsText: '', default: '', required: false, placeholder: '', help: '' })
}
const newArtifact = ref('')

// 多 Job 泳道模型
const jobs = ref<JobModel[]>([])

// 撤销/重做栈
const undoStack = ref<string[]>([])
const redoStack = ref<string[]>([])
const MAX_UNDO = 30

function uid(prefix: string) {
  return `${prefix}_${Math.random().toString(36).slice(2, 9)}`
}

function snapshotPayload(): string {
  return JSON.stringify({
    jobs: jobs.value,
    inputs: form.inputs,
    name: form.name,
  })
}

function restoreSnapshot(snap: string) {
  const parsed = JSON.parse(snap)
  if (Array.isArray(parsed)) {
    jobs.value = parsed
  } else if (parsed && typeof parsed === 'object') {
    if (Array.isArray(parsed.jobs)) jobs.value = parsed.jobs
    if (Array.isArray(parsed.inputs)) form.inputs = parsed.inputs
    if (typeof parsed.name === 'string') form.name = parsed.name
  }
  ensureSelection()
  scheduleDrawDag()
}

function pushUndoSnapshot() {
  undoStack.value.push(snapshotPayload())
  if (undoStack.value.length > MAX_UNDO) undoStack.value.shift()
  redoStack.value = []
}

function undoCanvas() {
  if (!undoStack.value.length) return
  redoStack.value.push(snapshotPayload())
  const snap = undoStack.value.pop()!
  restoreSnapshot(snap)
  message.info('已撤销上一步画布改动')
}

function redoCanvas() {
  if (!redoStack.value.length) return
  undoStack.value.push(snapshotPayload())
  const snap = redoStack.value.pop()!
  restoreSnapshot(snap)
  message.info('已重做画布改动')
}

const isReadOnly = computed(() => !!(form.repo_workflow_path.trim() && repoReadOnly.value))

const selectedJob = computed<JobModel | null>(() => jobs.value.find(j => j.id === selectedJobId.value) || jobs.value[0] || null)
const selectedStep = computed<FlowStepModel | null>(() => {
  if (!selectedJob.value) return null
  return selectedJob.value.steps.find(s => s.id === selectedStepId.value) || null
})

function ensureSelection() {
  if (!jobs.value.length) {
    selectedJobId.value = ''
    selectedStepId.value = ''
    return
  }
  if (!jobs.value.some(j => j.id === selectedJobId.value)) {
    selectedJobId.value = jobs.value[0].id
  }
  const j = selectedJob.value
  if (j && selectedStepId.value && !j.steps.some(s => s.id === selectedStepId.value)) {
    selectedStepId.value = j.steps[0]?.id || ''
  }
}

// 拓扑分层计算（按 needs 分列 Stage）
const stageLayout = computed(() => {
  const list = jobs.value
  const byKey = new Map(list.map(j => [j.key, j]))
  const depth = new Map<string, number>()
  const visiting = new Set<string>()
  let hasCycle = false

  function getDepth(key: string): number {
    if (depth.has(key)) return depth.get(key)!
    if (visiting.has(key)) { hasCycle = true; return 0 }
    visiting.add(key)
    const j = byKey.get(key)
    let d = 0
    if (j) {
      for (const nk of j.needs || []) {
        if (nk !== key && byKey.has(nk)) {
          d = Math.max(d, getDepth(nk) + 1)
        }
      }
    }
    visiting.delete(key)
    depth.set(key, d)
    return d
  }

  for (const j of list) getDepth(j.key)
  const maxD = Math.max(0, ...Array.from(depth.values()))
  const stages: JobModel[][] = Array.from({ length: maxD + 1 }, () => [])
  for (const j of list) {
    stages[depth.get(j.key) || 0].push(j)
  }
  return { stages: stages.filter(col => col.length > 0), hasCycle }
})

// 实时 SVG 贝塞尔曲线层
const stageWrapRef = ref<HTMLElement | null>(null)
const svgSize = reactive({ width: 800, height: 420 })
interface DagEdgePath {
  id: string
  d: string
  active: boolean
}
const dagEdges = ref<DagEdgePath[]>([])
let resizeObs: ResizeObserver | null = null
let rafId: number | null = null

function drawDagConnections() {
  const wrap = stageWrapRef.value
  if (!wrap) return
  const scale = canvasScale.value || 1
  const wrapRect = wrap.getBoundingClientRect()
  const nodeEls = wrap.querySelectorAll('[data-dag-node]')
  let maxRight = 0
  let maxBottom = 0
  nodeEls.forEach(el => {
    const r = el.getBoundingClientRect()
    maxRight = Math.max(maxRight, (r.right - wrapRect.left) / scale)
    maxBottom = Math.max(maxBottom, (r.bottom - wrapRect.top) / scale)
  })
  svgSize.width = Math.max(wrap.scrollWidth, Math.ceil(maxRight + 80), 600)
  svgSize.height = Math.max(wrap.scrollHeight, Math.ceil(maxBottom + 80), 320)

  const byKey = new Map(jobs.value.map(j => [j.key, j]))
  const activeKey = (inspectorTab.value === 'job' || inspectorTab.value === 'step') ? selectedJob.value?.key || null : null

  const dependedKeys = new Set<string>()
  for (const j of jobs.value) {
    for (const nk of j.needs || []) {
      if (byKey.has(nk) && nk !== j.key) dependedKeys.add(nk)
    }
  }

  const rawEdges: Array<{ from: string; to: string; active: boolean }> = []
  for (const j of jobs.value) {
    const validNeeds = (j.needs || []).filter(nk => byKey.has(nk) && nk !== j.key)
    if (!validNeeds.length) {
      rawEdges.push({ from: '__start__', to: j.key, active: activeKey === j.key })
    } else {
      for (const nk of validNeeds) {
        rawEdges.push({ from: nk, to: j.key, active: activeKey === j.key || activeKey === nk })
      }
    }
    if (!dependedKeys.has(j.key)) {
      rawEdges.push({ from: j.key, to: '__end__', active: activeKey === j.key })
    }
  }

  function portPos(key: string, side: 'in' | 'out') {
    const el = wrap!.querySelector(`[data-port-${side}="${CSS.escape(key)}"]`) as HTMLElement | null
    if (!el) return null
    const r = el.getBoundingClientRect()
    return {
      x: (r.left - wrapRect.left + r.width / 2) / scale,
      y: (r.top - wrapRect.top + r.height / 2) / scale,
    }
  }

  rawEdges.sort((a, b) => Number(a.active) - Number(b.active))
  const computedPaths: DagEdgePath[] = []
  for (const e of rawEdges) {
    const p1 = portPos(e.from, 'out')
    const p2 = portPos(e.to, 'in')
    if (!p1 || !p2) continue
    const dx = Math.max(44, Math.abs(p2.x - p1.x) * 0.52)
    const d = `M ${p1.x.toFixed(1)} ${p1.y.toFixed(1)} C ${(p1.x + dx).toFixed(1)} ${p1.y.toFixed(1)}, ${(p2.x - dx).toFixed(1)} ${p2.y.toFixed(1)}, ${(p2.x - 3).toFixed(1)} ${p2.y.toFixed(1)}`
    computedPaths.push({ id: `${e.from}->${e.to}`, d, active: e.active })
  }
  dagEdges.value = computedPaths
}

function scheduleDrawDag() {
  if (rafId !== null) cancelAnimationFrame(rafId)
  rafId = requestAnimationFrame(() => {
    rafId = null
    nextTick(() => drawDagConnections())
  })
}

watch([jobs, selectedJobId, selectedStepId, inspectorTab, paletteCollapsed, mode], () => {
  scheduleDrawDag()
}, { deep: true })

watch([inspectorCollapsed, canvasScale], () => {
  scheduleDrawDag()
})

// 浮动 9 类节点插入浮层
const picker = reactive({
  open: false,
  jobId: '',
  insertIndex: 0,
  left: 120,
  top: 120,
  query: '',
})

const pickerJobName = computed(() => jobs.value.find(j => j.id === picker.jobId)?.name || '当前分支')

const filteredPickerGroups = computed(() => {
  const kw = picker.query.trim().toLowerCase()
  return PALETTE_GROUPS.map(grp => ({
    group: grp,
    items: Object.entries(NODE_META)
      .filter(([k, v]) => v.group === grp && (!kw || v.label.toLowerCase().includes(kw) || k.includes(kw)))
      .map(([kind, meta]) => ({ kind, ...meta })),
  })).filter(g => g.items.length > 0)
})

function openInsertPickerAt(jobId: string, insertIndex: number, clientX: number, clientY: number) {
  if (isReadOnly.value) return
  closeCtx()
  const popW = 300
  const popH = 380
  let left = clientX - popW / 2
  let top = clientY + 8
  if (left + popW > window.innerWidth - 12) left = window.innerWidth - popW - 12
  if (left < 12) left = 12
  if (top + popH > window.innerHeight - 12) top = Math.max(12, clientY - popH - 8)
  picker.jobId = jobId
  picker.insertIndex = insertIndex
  picker.left = Math.round(left)
  picker.top = Math.round(top)
  picker.query = ''
  picker.open = true
}

function openInsertPicker(jobId: string, insertIndex: number, ev: MouseEvent) {
  if (isReadOnly.value) return
  ev.stopPropagation()
  const rect = (ev.currentTarget as HTMLElement).getBoundingClientRect()
  openInsertPickerAt(jobId, insertIndex, rect.left + rect.width / 2, rect.bottom)
}

function closeInsertPicker() {
  picker.open = false
}

function createTypedStep(kind: string): FlowStepModel {
  const ns = newStep(kind)
  const meta = NODE_META[kind] || NODE_META.shell
  ns.name = meta.label
  if (kind === 'shell' || kind === 'deploy') ns.cmd = meta.defaultCmd
  else if (kind === 'health_check' || kind === 'run_tests') ns.base_url = meta.defaultCmd
  else if (kind === 'ai_api_test') { ns.openapi = 'openapi.yaml'; ns.base_url = 'http://127.0.0.1:8080' }
  else if (kind === 'remote_action') ns.action_id = meta.defaultCmd
  else if (kind === 'ui_test') ns.script = meta.defaultCmd
  else if (kind === 'upload') ns.local = meta.defaultCmd
  return ns
}

function pickInsertKind(kind: string) {
  const job = jobs.value.find(j => j.id === picker.jobId)
  if (!job) { closeInsertPicker(); return }
  pushUndoSnapshot()
  const ns = createTypedStep(kind)
  job.steps.splice(picker.insertIndex, 0, ns)
  selectedJobId.value = job.id
  selectedStepId.value = ns.id
  inspectorTab.value = 'step'
  closeInsertPicker()
  message.success(`已插入「${ns.name}」到 ${job.name} #${picker.insertIndex + 1}`)
}

// 左侧节点库拖拽 / 步骤卡片拖拽重排与跨分支移动
const draggingKind = ref<string | null>(null)
const draggingStep = ref<{ fromJobId: string; stepId: string } | null>(null)
const stepDropTarget = ref<{ jobId: string; index: number } | null>(null)
const dragOverJobId = ref<string | null>(null)

function clearStepDrag() {
  draggingKind.value = null
  draggingStep.value = null
  stepDropTarget.value = null
  dragOverJobId.value = null
}

function onPaletteDragStart(kind: string, ev: DragEvent) {
  if (isReadOnly.value) return
  draggingStep.value = null
  draggingKind.value = kind
  closeCtx()
  ev.dataTransfer?.setData('text/plain', kind)
  if (ev.dataTransfer) ev.dataTransfer.effectAllowed = 'copy'
}

function onPaletteClick(kind: string) {
  if (isReadOnly.value) return
  const targetJob = selectedJob.value || jobs.value[0]
  if (!targetJob) return
  pushUndoSnapshot()
  const ns = createTypedStep(kind)
  targetJob.steps.push(ns)
  selectedJobId.value = targetJob.id
  selectedStepId.value = ns.id
  inspectorTab.value = 'step'
  message.success(`已追加「${ns.name}」到 ${targetJob.name}`)
}

function onStepDragStart(jobId: string, stepId: string, ev: DragEvent) {
  if (isReadOnly.value) { ev.preventDefault(); return }
  ev.stopPropagation()
  draggingKind.value = null
  draggingStep.value = { fromJobId: jobId, stepId }
  closeCtx()
  ev.dataTransfer?.setData('application/x-kf-step', JSON.stringify({ fromJobId: jobId, stepId }))
  if (ev.dataTransfer) ev.dataTransfer.effectAllowed = 'move'
}

function onStepDragOver(jobId: string, si: number, ev: DragEvent) {
  if (isReadOnly.value || (!draggingStep.value && !draggingKind.value)) return
  const rect = (ev.currentTarget as HTMLElement).getBoundingClientRect()
  const after = ev.clientY > rect.top + rect.height / 2
  dragOverJobId.value = jobId
  stepDropTarget.value = { jobId, index: after ? si + 1 : si }
}

function readDraggedStep(ev: DragEvent): { fromJobId: string; stepId: string } | null {
  if (draggingStep.value) return draggingStep.value
  const raw = ev.dataTransfer?.getData('application/x-kf-step')
  if (!raw) return null
  try {
    const parsed = JSON.parse(raw)
    if (parsed?.fromJobId && parsed?.stepId) return parsed
  } catch { /* ignore */ }
  return null
}

function applyStepDropAt(targetJobId: string, rawIndex: number, ev: DragEvent) {
  if (isReadOnly.value) { clearStepDrag(); return }
  const toJob = jobs.value.find(j => j.id === targetJobId)
  if (!toJob) { clearStepDrag(); return }

  const movedPayload = readDraggedStep(ev)
  if (movedPayload) {
    const fromJob = jobs.value.find(j => j.id === movedPayload.fromJobId)
    const fromIdx = fromJob?.steps.findIndex(s => s.id === movedPayload.stepId) ?? -1
    if (fromJob && fromIdx >= 0) {
      let insertAt = rawIndex
      if (fromJob.id === toJob.id) {
        if (insertAt === fromIdx || insertAt === fromIdx + 1) { clearStepDrag(); return }
        if (insertAt > fromIdx) insertAt -= 1
      }
      pushUndoSnapshot()
      const [moved] = fromJob.steps.splice(fromIdx, 1)
      toJob.steps.splice(Math.max(0, Math.min(insertAt, toJob.steps.length)), 0, moved)
      selectedJobId.value = toJob.id
      selectedStepId.value = moved.id
      inspectorTab.value = 'step'
      message.success(fromJob.id === toJob.id ? `已调整「${moved.name}」顺序` : `已移动「${moved.name}」到 ${toJob.name}`)
    }
    clearStepDrag()
    return
  }

  const kind = draggingKind.value || ev.dataTransfer?.getData('text/plain')
  clearStepDrag()
  if (!kind || !NODE_META[kind]) return
  pushUndoSnapshot()
  const ns = createTypedStep(kind)
  const insertAt = Math.max(0, Math.min(rawIndex, toJob.steps.length))
  toJob.steps.splice(insertAt, 0, ns)
  selectedJobId.value = toJob.id
  selectedStepId.value = ns.id
  inspectorTab.value = 'step'
  message.success(`已拖入「${ns.name}」到 ${toJob.name}`)
}

function onStepDrop(jobId: string, ev: DragEvent) {
  ev.preventDefault()
  ev.stopPropagation()
  const job = jobs.value.find(j => j.id === jobId)
  const idx = stepDropTarget.value?.jobId === jobId ? stepDropTarget.value.index : (job?.steps.length || 0)
  applyStepDropAt(jobId, idx, ev)
}

function onJobDrop(jobId: string, ev: DragEvent) {
  ev.preventDefault()
  const job = jobs.value.find(j => j.id === jobId)
  const idx = stepDropTarget.value?.jobId === jobId ? stepDropTarget.value.index : (job?.steps.length || 0)
  applyStepDropAt(jobId, idx, ev)
}

// 非破坏性节点自由拖动（仅视觉偏移，不影响 needs / YAML / dirty）
const nodeOffsets = reactive<Record<string, { x: number; y: number }>>({})
const draggingNodeKey = ref<string | null>(null)
const hasCustomOffsets = computed(() =>
  Object.values(nodeOffsets).some(o => o && (Math.abs(o.x) > 0.5 || Math.abs(o.y) > 0.5))
)
let suppressNextJobClick = false
let activeNodeDragCleanup: (() => void) | null = null

function offsetStorageKey() {
  return 'kf_flow_offsets_' + (editId.value || 'draft')
}
function hasNodeOffset(key: string) {
  const o = nodeOffsets[key]
  return !!(o && (Math.abs(o.x) > 0.5 || Math.abs(o.y) > 0.5))
}
function nodeOffsetStyle(key: string) {
  const o = nodeOffsets[key]
  if (!o || (Math.abs(o.x) <= 0.5 && Math.abs(o.y) <= 0.5)) return undefined
  return { transform: `translate(${Math.round(o.x)}px, ${Math.round(o.y)}px)` }
}
function saveNodeOffsets() {
  try {
    const clean: Record<string, { x: number; y: number }> = {}
    for (const [k, v] of Object.entries(nodeOffsets)) {
      if (v && (Math.abs(v.x) > 0.5 || Math.abs(v.y) > 0.5)) {
        clean[k] = { x: Math.round(v.x), y: Math.round(v.y) }
      }
    }
    if (Object.keys(clean).length) localStorage.setItem(offsetStorageKey(), JSON.stringify(clean))
    else localStorage.removeItem(offsetStorageKey())
  } catch { /* ignore */ }
}
function loadNodeOffsets() {
  for (const k of Object.keys(nodeOffsets)) delete nodeOffsets[k]
  try {
    const raw = localStorage.getItem(offsetStorageKey())
    if (!raw) return
    const parsed = JSON.parse(raw)
    const validJobKeys = new Set(jobs.value.map(j => j.key))
    for (const [k, v] of Object.entries(parsed || {})) {
      if (k !== '__start__' && k !== '__end__' && !validJobKeys.has(k)) continue
      const o = v as { x?: number; y?: number }
      if (typeof o?.x === 'number' && typeof o?.y === 'number') {
        nodeOffsets[k] = { x: Math.round(o.x), y: Math.round(o.y) }
      }
    }
  } catch { /* ignore */ }
}
function resetNodeOffset(key: string) {
  delete nodeOffsets[key]
  saveNodeOffsets()
  scheduleDrawDag()
}
function resetAllNodeOffsets() {
  for (const k of Object.keys(nodeOffsets)) delete nodeOffsets[k]
  saveNodeOffsets()
  scheduleDrawDag()
  message.info('已复位全部节点位置')
}
function onNodeDragStart(key: string, ev: MouseEvent) {
  if (ev.button !== 0 || spaceHeld.value) return
  if ((ev.target as HTMLElement | null)?.closest('button, input, textarea, select, a')) return
  const nodeEl = (ev.currentTarget as HTMLElement).closest('[data-dag-node]') as HTMLElement | null
  const wrap = stageWrapRef.value
  if (!nodeEl || !wrap) return
  ev.preventDefault()

  const scale = canvasScale.value || 1
  const startClientX = ev.clientX
  const startClientY = ev.clientY
  const startOffX = nodeOffsets[key]?.x || 0
  const startOffY = nodeOffsets[key]?.y || 0
  const wrapRect = wrap.getBoundingClientRect()
  const elRect = nodeEl.getBoundingClientRect()
  const minX = startOffX - (elRect.left - wrapRect.left) / scale + 8
  const minY = startOffY - (elRect.top - wrapRect.top) / scale + 8
  let engaged = false

  const onMove = (me: MouseEvent) => {
    const dx = me.clientX - startClientX
    const dy = me.clientY - startClientY
    if (!engaged) {
      if (Math.hypot(dx, dy) <= 4) return
      engaged = true
      draggingNodeKey.value = key
      closeCtx()
    }
    const nx = Math.max(minX, startOffX + dx / scale)
    const ny = Math.max(minY, startOffY + dy / scale)
    nodeOffsets[key] = { x: Math.round(nx), y: Math.round(ny) }
    scheduleDrawDag()
  }
  const cleanup = () => {
    window.removeEventListener('mousemove', onMove)
    window.removeEventListener('mouseup', onUp)
    activeNodeDragCleanup = null
  }
  const onUp = () => {
    cleanup()
    if (engaged) {
      suppressNextJobClick = true
      setTimeout(() => { suppressNextJobClick = false }, 0)
      draggingNodeKey.value = null
      saveNodeOffsets()
      scheduleDrawDag()
    }
  }
  activeNodeDragCleanup?.()
  activeNodeDragCleanup = cleanup
  window.addEventListener('mousemove', onMove)
  window.addEventListener('mouseup', onUp)
}

// 自定义画布右键菜单
const ctx = reactive<{
  show: boolean
  x: number
  y: number
  items: CtxItem[]
  kind: 'step' | 'job' | 'canvas' | 'terminal'
  jobId: string
  stepIndex: number
  stageIdx: number
  nodeKey: string
}>({ show: false, x: 0, y: 0, items: [], kind: 'canvas', jobId: '', stepIndex: -1, stageIdx: 0, nodeKey: '' })

function closeCtx() {
  ctx.show = false
}

function openStepCtx(job: JobModel, si: number, ev: MouseEvent) {
  const step = job.steps[si]
  if (!step) return
  closeInsertPicker()
  selectStep(job, step)
  ctx.kind = 'step'
  ctx.jobId = job.id
  ctx.stepIndex = si
  ctx.nodeKey = job.key
  ctx.x = ev.clientX
  ctx.y = ev.clientY
  ctx.items = [
    { key: 'step-edit', label: '编辑步骤属性' },
    { divider: true },
    { key: 'step-insert-before', label: '在上方插入步骤…', disabled: isReadOnly.value },
    { key: 'step-insert-after', label: '在下方插入步骤…', disabled: isReadOnly.value },
    { divider: true },
    { key: 'step-up', label: '上移步骤', disabled: isReadOnly.value || si === 0 },
    { key: 'step-down', label: '下移步骤', disabled: isReadOnly.value || si >= job.steps.length - 1 },
    { key: 'step-dup', label: '复制步骤', disabled: isReadOnly.value },
    { key: 'step-toggle', label: isStepDisabled(step) ? '启用此步骤' : '禁用此步骤', disabled: isReadOnly.value },
    { divider: true },
    { key: 'step-del', label: '删除步骤', danger: true, disabled: isReadOnly.value },
  ]
  ctx.show = true
}

function openJobCtx(job: JobModel, stageIdx: number, ev: MouseEvent) {
  closeInsertPicker()
  selectJob(job)
  ctx.kind = 'job'
  ctx.jobId = job.id
  ctx.stageIdx = stageIdx
  ctx.nodeKey = job.key
  ctx.x = ev.clientX
  ctx.y = ev.clientY
  const items: CtxItem[] = [
    { key: 'job-edit', label: '编辑分支配置' },
    { key: 'job-append-step', label: '追加步骤…', disabled: isReadOnly.value },
    { divider: true },
    { key: 'job-add-parallel', label: '同阶段添加并行分支', disabled: isReadOnly.value },
    { key: 'job-add-downstream', label: '添加下游依赖分支', disabled: isReadOnly.value },
    { key: 'job-dup', label: '复制此分支', disabled: isReadOnly.value },
  ]
  if (hasNodeOffset(job.key)) {
    items.push({ key: 'node-reset-pos', label: '重置此节点位置' })
  }
  items.push(
    { divider: true },
    { key: 'job-del', label: '删除此分支', danger: true, disabled: isReadOnly.value || jobs.value.length <= 1 },
  )
  ctx.items = items
  ctx.show = true
}

function openTerminalCtx(nodeKey: '__start__' | '__end__', ev: MouseEvent) {
  closeInsertPicker()
  ctx.kind = 'terminal'
  ctx.nodeKey = nodeKey
  ctx.x = ev.clientX
  ctx.y = ev.clientY
  ctx.items = [
    { key: 'node-reset-pos', label: '重置此节点位置', disabled: !hasNodeOffset(nodeKey) },
    { key: 'canvas-reset-layout', label: '复位全部节点位置', disabled: !hasCustomOffsets.value },
    { divider: true },
    { key: 'canvas-fit', label: '适应画布宽度' },
  ]
  ctx.show = true
}

function openCanvasCtx(ev: MouseEvent) {
  closeInsertPicker()
  ctx.kind = 'canvas'
  ctx.x = ev.clientX
  ctx.y = ev.clientY
  ctx.items = [
    { key: 'canvas-add-job', label: '新建任务分支 (Job)', disabled: isReadOnly.value },
    { key: 'canvas-global', label: '工作流全局配置' },
    { divider: true },
    { key: 'canvas-fit', label: '适应画布宽度' },
    { key: 'canvas-zoom-100', label: '重置缩放 (100%)' },
    { key: 'canvas-reset-layout', label: '复位全部节点位置', disabled: !hasCustomOffsets.value },
    { divider: true },
    { key: 'canvas-undo', label: '撤销', shortcut: '⌘Z', disabled: !undoStack.value.length },
    { key: 'canvas-redo', label: '重做', shortcut: '⇧⌘Z', disabled: !redoStack.value.length },
    { divider: true },
    { key: 'canvas-dryrun', label: 'Dry Run 预检' },
    { key: 'canvas-yaml', label: '切换 YAML 源码' },
  ]
  ctx.show = true
}

function onCtxSelect(key: string) {
  const { jobId, stepIndex, stageIdx, nodeKey, x, y } = ctx
  closeCtx()
  const job = jobs.value.find(j => j.id === jobId)
  if (key === 'step-edit') {
    if (job && job.steps[stepIndex]) selectStep(job, job.steps[stepIndex])
    inspectorCollapsed.value = false
  } else if (key === 'step-insert-before' && job) {
    openInsertPickerAt(job.id, stepIndex, x, y)
  } else if (key === 'step-insert-after' && job) {
    openInsertPickerAt(job.id, stepIndex + 1, x, y)
  } else if (key === 'step-up' && job) {
    moveStep(job, stepIndex, -1)
  } else if (key === 'step-down' && job) {
    moveStep(job, stepIndex, 1)
  } else if (key === 'step-dup' && job) {
    duplicateStep(job, stepIndex)
  } else if (key === 'step-toggle' && job && job.steps[stepIndex]) {
    toggleStepDisabled(job.steps[stepIndex])
  } else if (key === 'step-del' && job) {
    deleteStep(job, stepIndex)
  } else if (key === 'job-edit' && job) {
    selectJob(job)
    inspectorCollapsed.value = false
  } else if (key === 'job-append-step' && job) {
    openInsertPickerAt(job.id, job.steps.length, x, y)
  } else if (key === 'job-add-parallel') {
    addParallelInStage(stageIdx)
  } else if (key === 'job-add-downstream' && job) {
    addDownstreamBranch(job)
  } else if (key === 'job-dup' && job) {
    duplicateJobBranch(job)
  } else if (key === 'job-del' && job) {
    deleteJobBranch(job)
  } else if (key === 'node-reset-pos' && nodeKey) {
    resetNodeOffset(nodeKey)
  } else if (key === 'canvas-add-job') {
    addJobBranch()
  } else if (key === 'canvas-global') {
    inspectorTab.value = 'global'
    inspectorCollapsed.value = false
  } else if (key === 'canvas-fit') {
    fitCanvasToView(false)
  } else if (key === 'canvas-zoom-100') {
    canvasScale.value = 1
  } else if (key === 'canvas-reset-layout') {
    resetAllNodeOffsets()
  } else if (key === 'canvas-undo') {
    undoCanvas()
  } else if (key === 'canvas-redo') {
    redoCanvas()
  } else if (key === 'canvas-dryrun') {
    runDryRun()
  } else if (key === 'canvas-yaml') {
    switchMode('yaml')
  }
}

// Job 分支管理
function uniqueJobKey(base = 'job'): string {
  const existing = new Set(jobs.value.map(j => j.key))
  let idx = jobs.value.length + 1
  while (existing.has(`${base}_${idx}`)) idx++
  return `${base}_${idx}`
}

function addJobBranch(needs: string[] = []) {
  if (isReadOnly.value) return
  pushUndoSnapshot()
  const key = uniqueJobKey('job')
  const ns = createTypedStep('shell')
  const nj: JobModel = {
    id: uid('j'),
    key,
    name: `任务分支 ${jobs.value.length + 1}`,
    target: form.target || 'local',
    target_server: form.target_server || '',
    needs: [...needs],
    steps: [ns],
  }
  jobs.value.push(nj)
  selectedJobId.value = nj.id
  selectedStepId.value = ns.id
  inspectorTab.value = 'job'
  message.success(`已新建任务分支「${nj.name}」`)
}

function addParallelInStage(stageIdx: number) {
  const col = stageLayout.value.stages[stageIdx] || []
  const sampleNeeds = col[0]?.needs ? [...col[0].needs] : []
  addJobBranch(sampleNeeds)
}

function addDownstreamBranch(job: JobModel) {
  addJobBranch([job.key])
}

function duplicateJobBranch(job: JobModel) {
  if (isReadOnly.value) return
  pushUndoSnapshot()
  const cloned: JobModel = JSON.parse(JSON.stringify(job))
  cloned.id = uid('j')
  cloned.key = uniqueJobKey(job.key)
  cloned.name = `${job.name} 副本`
  cloned.steps = cloned.steps.map(s => ({ ...s, id: newStep(s.kind).id }))
  jobs.value.push(cloned)
  selectedJobId.value = cloned.id
  selectedStepId.value = cloned.steps[0]?.id || ''
  inspectorTab.value = 'job'
  message.success(`已复制分支「${cloned.name}」`)
}

async function deleteJobBranch(job: JobModel) {
  if (isReadOnly.value || jobs.value.length <= 1) return
  const ok = await confirmDialog(dialog, {
    title: '删除任务分支',
    content: `确认删除任务分支「${job.name}」及其下 ${job.steps.length} 个步骤？`,
    positiveText: '确认删除',
    negativeText: '取消',
  })
  if (!ok) return
  pushUndoSnapshot()
  jobs.value = jobs.value.filter(j => j.id !== job.id)
  for (const j of jobs.value) {
    j.needs = (j.needs || []).filter(nk => nk !== job.key)
  }
  ensureSelection()
  message.success(`已删除分支「${job.name}」`)
}

function toggleJobNeed(job: JobModel, upstreamKey: string, checked: boolean) {
  if (isReadOnly.value) return
  pushUndoSnapshot()
  const cur = new Set(job.needs || [])
  if (checked) cur.add(upstreamKey)
  else cur.delete(upstreamKey)
  job.needs = Array.from(cur)
}

function onJobKeyBlur(job: JobModel, oldKey: string) {
  const cleaned = job.key.trim().replace(/[^\w-]/g, '_') || oldKey
  if (cleaned === oldKey) { job.key = oldKey; return }
  if (jobs.value.some(j => j.id !== job.id && j.key === cleaned)) {
    message.warning(`分支标识 ${cleaned} 已存在`)
    job.key = oldKey
    return
  }
  job.key = cleaned
  if (nodeOffsets[oldKey]) {
    nodeOffsets[cleaned] = nodeOffsets[oldKey]
    delete nodeOffsets[oldKey]
    saveNodeOffsets()
  }
  for (const j of jobs.value) {
    if (j.needs?.includes(oldKey)) {
      j.needs = j.needs.map(nk => (nk === oldKey ? cleaned : nk))
    }
  }
}

// 步骤操作：选择、上移、下移、复制、禁用、删除
function selectJob(job: JobModel) {
  if (suppressNextJobClick) return
  selectedJobId.value = job.id
  inspectorTab.value = 'job'
}

function selectStep(job: JobModel, step: FlowStepModel) {
  selectedJobId.value = job.id
  selectedStepId.value = step.id
  inspectorTab.value = 'step'
}

function moveStep(job: JobModel, idx: number, delta: -1 | 1) {
  if (isReadOnly.value) return
  const nextIdx = idx + delta
  if (nextIdx < 0 || nextIdx >= job.steps.length) return
  pushUndoSnapshot()
  const [item] = job.steps.splice(idx, 1)
  job.steps.splice(nextIdx, 0, item)
}

function duplicateStep(job: JobModel, idx: number) {
  if (isReadOnly.value) return
  const cur = job.steps[idx]
  if (!cur) return
  pushUndoSnapshot()
  const copy = JSON.parse(JSON.stringify(cur)) as FlowStepModel
  copy.id = newStep(cur.kind).id
  copy.name = `${cur.name} 副本`
  job.steps.splice(idx + 1, 0, copy)
  selectedJobId.value = job.id
  selectedStepId.value = copy.id
  inspectorTab.value = 'step'
  message.success(`已复制步骤「${copy.name}」`)
}

function isStepDisabled(step: FlowStepModel | null): boolean {
  return !!step && (step.if_expr || '').trim() === 'false'
}

function toggleStepDisabled(step: FlowStepModel) {
  if (isReadOnly.value) return
  pushUndoSnapshot()
  if (isStepDisabled(step)) {
    step.if_expr = ''
    message.success(`已恢复启用「${step.name}」`)
  } else {
    step.if_expr = 'false'
    message.info(`已禁用「${step.name}」（运行时将跳过）`)
  }
}

function deleteStep(job: JobModel, idx: number) {
  if (isReadOnly.value) return
  const removed = job.steps[idx]
  if (!removed) return
  pushUndoSnapshot()
  job.steps.splice(idx, 1)
  if (selectedStepId.value === removed.id) {
    selectedStepId.value = job.steps[Math.max(0, idx - 1)]?.id || ''
  }
  message.info(`已删除步骤「${removed.name}」`)
}

function stepSummary(s: FlowStepModel): string {
  if (s.kind === 'shell' || s.kind === 'deploy') return (s.cmd || '').split('\n')[0] || '（未配置脚本）'
  if (s.kind === 'health_check') return s.base_url || s.services || '（未配置探活目标）'
  if (s.kind === 'run_tests') return s.base_url || '（未配置测试目标）'
  if (s.kind === 'ai_api_test') return s.openapi || s.base_url || '（未配置 OpenAPI）'
  if (s.kind === 'remote_action') {
    if (!s.action_id) return '（未配置动作）'
    const pk = Object.keys(s.plugin_params || {})
    return pk.length ? `${s.action_id} (${pk.length} 参数)` : s.action_id
  }
  if (s.kind === 'ui_test') return s.script || '（未配置脚本）'
  if (s.kind === 'approval') return s.approvers?.length ? `审批人：${s.approvers.join(', ')}` : '任意管理员审批'
  if (s.kind === 'upload') return s.local ? `${s.local} → ${s.remote_dir || '默认目录'}` : '（未配置上传路径）'
  return '（未配置）'
}

// 变量快捷插入芯片（入参 / 环境变量与凭据 / 上游 Job）
const inputVarChips = computed(() => {
  const declared = form.inputs.map(i => i.key.trim()).filter(Boolean)
  const keys = ['BRANCH', ...declared, 'ENV', 'TAG']
  return keys
    .filter((k, i) => keys.findIndex(x => x.toLowerCase() === k.toLowerCase()) === i)
    .map(k => `\${inputs.${k}}`)
})
const envAndSecretChips = computed(() => {
  const fromForm = form.envRows
    .filter(r => r.key.trim())
    .map(r => (r.source === 'cred' ? `\${secrets.${r.key.trim()}}` : `\${env.${r.key.trim()}}`))
  return Array.from(new Set(fromForm))
})
const upstreamVarChips = computed(() => {
  const needs = selectedJob.value?.needs || []
  return needs.flatMap(nk => [`\${needs.${nk}.outputs.artifact}`, `\${needs.${nk}.result}`])
})

function insertVarToken(token: string) {
  if (isReadOnly.value || !selectedStep.value) return
  const s = selectedStep.value
  if (lastFocusedField.value === 'if') {
    const cur = s.if_expr || ''
    s.if_expr = cur ? `${cur} ${token}` : token
    message.success(`已插入到条件表达式：${token}`)
    return
  }
  if (lastFocusedField.value.startsWith('plugin_param:')) {
    const pk = lastFocusedField.value.slice('plugin_param:'.length)
    if (!s.plugin_params) s.plugin_params = {}
    const cur = String(s.plugin_params[pk] ?? '')
    s.plugin_params[pk] = cur ? `${cur}${token}` : token
    message.success(`已插入到参数 ${pk}：${token}`)
    return
  }
  const field: keyof FlowStepModel =
    s.kind === 'shell' || s.kind === 'deploy' ? 'cmd'
      : s.kind === 'health_check' || s.kind === 'run_tests' || s.kind === 'ai_api_test' ? 'base_url'
        : s.kind === 'ui_test' ? 'script'
          : s.kind === 'upload' ? (lastFocusedField.value === 'upload_remote' ? 'remote_dir' : 'local')
            : 'cmd'
  const cur = String((s as any)[field] || '')
  const sep = field === 'cmd' && cur && !cur.endsWith(' ') && !cur.endsWith('\n') ? ' ' : ''
  ;(s as any)[field] = `${cur}${sep}${token}`
  message.success(`已插入变量：${token}`)
}

// 串联泳道内部步骤并转后端结构
function serializeJobSteps(list: FlowStepModel[]) {
  const cloned = list.map(s => ({ ...s, next: [] as string[] }))
  for (let i = 0; i < cloned.length - 1; i++) {
    cloned[i].next = [cloned[i + 1].id]
  }
  return toBackendSteps(cloned)
}

// 工具链与环境变量转换
const tcFromForm = () => Object.fromEntries(
  Object.entries({ jdk: form.jdk, maven: form.maven, node: form.node, rust: form.rust, go: form.go, ...(form.customTc || {}) }).filter(([, v]) => v)
)
function cleanJobTc(tc?: Record<string, any>) {
  if (!tc || typeof tc !== 'object') return {}
  return Object.fromEntries(Object.entries(tc).filter(([, v]) => v !== undefined && v !== null && String(v).trim() !== ''))
}
function getJobTc(key: string): string | null {
  const v = selectedJob.value?.toolchain?.[key]
  return v !== undefined && v !== null && String(v).trim() !== '' ? String(v) : null
}
function setJobTc(key: string, val: string | null) {
  if (!selectedJob.value) return
  const next = { ...(selectedJob.value.toolchain || {}) }
  if (val && val.trim()) next[key] = val.trim()
  else delete next[key]
  selectedJob.value.toolchain = next
}
function tcOpts(tool: string, base: string[]) {
  const fromAgent: string[] = []
  if (selectedJob.value?.target === 'agent') {
    for (const a of matchedAgentsForSelectedJob.value) {
      for (const t of (a.capabilities?.toolchains || [])) {
        if (t.version && t.version !== '?' && (t.tool === tool || (tool === 'java' && t.tool === 'jdk'))) {
          fromAgent.push(String(t.version))
        }
      }
    }
  }
  return [...new Set([...base, ...(detectedByTool.value[tool] || []), ...fromAgent])].map(v => ({ label: v, value: v }))
}
function tcPlaceholder(probeKey: string) {
  return localProbe.value[probeKey] ? `本机 ${localProbe.value[probeKey]}` : '留空不校验'
}
const envObjFromForm = () => {
  const o: Record<string, string> = {}
  for (const r of form.envRows) {
    if (r.key.trim()) o[r.key.trim()] = r.source === 'cred' && r.value ? `cred:${r.value}` : r.value
  }
  return o
}

function inputsFromBackend(arr: any): InputModel[] {
  if (!Array.isArray(arr)) return []
  return arr.map((i: any) => ({
    key: String(i.key || ''),
    label: String(i.label || ''),
    type: (['text', 'textarea', 'number', 'boolean', 'choice'].includes(i.type) ? i.type : 'text') as InputModel['type'],
    widget: i.widget === 'radio' ? 'radio' : 'select',
    optionsText: Array.isArray(i.options) ? i.options.join('\n') : String(i.options || ''),
    default: i.default !== undefined && i.default !== null ? String(i.default) : '',
    required: !!i.required,
    placeholder: String(i.placeholder || ''),
    help: String(i.help || ''),
  }))
}
function inputsToBackend(list: InputModel[]) {
  return list.filter(i => i.key.trim()).map(i => {
    const o: any = {
      key: i.key.trim(),
      label: i.label.trim() || i.key.trim(),
      type: i.type,
      default: i.type === 'boolean' ? (String(i.default).toLowerCase() === 'true' ? 'true' : 'false') : i.default,
      required: !!i.required,
    }
    if (i.placeholder.trim()) o.placeholder = i.placeholder.trim()
    if (i.help.trim()) o.help = i.help.trim()
    if (i.type === 'choice') {
      o.widget = i.widget
      o.options = i.optionsText.split('\n').map(s => s.trim()).filter(Boolean)
    }
    return o
  })
}

function addArtifact() {
  const v = newArtifact.value.trim()
  if (!v) return
  if (!form.artifacts.includes(v)) form.artifacts.push(v)
  newArtifact.value = ''
}

// YAML 模式双向同步（Monaco）
const yamlContainer = ref<HTMLElement | null>(null)
const yamlText = ref('')
const yamlError = ref('')
const yamlErrorList = ref<string[]>([])
let yamlEditor: YamlEditorHandle | null = null

async function switchMode(next: 'canvas' | 'yaml') {
  if (next === mode.value) return
  if (next === 'yaml') {
    mode.value = 'yaml'
    await refreshYaml()
    await nextTick()
    if (yamlContainer.value && !yamlEditor) {
      yamlEditor = createYamlEditor(yamlContainer.value, yamlText.value, v => { yamlText.value = v; yamlError.value = '' }, uiPrefs.theme === 'dark', uiPrefs.style)
    }
    yamlEditor?.setValue(yamlText.value)
    setTimeout(() => yamlEditor?.layout(), 60)
    setTimeout(() => yamlEditor?.layout(), 220)
  } else {
    const ok = await applyYaml(false)
    if (ok) {
      mode.value = 'canvas'
      scheduleDrawDag()
    }
  }
}

async function refreshYaml(forceGenerate = false) {
  try {
    const hasJobMeta = jobs.value.length > 1 || jobs.value.some(j => j.checkout !== undefined || j.checkout_mode !== undefined)
    if (hasJobMeta) {
      if (!forceGenerate && !dirty.value && editId.value && form.repo_workflow_path.trim()) {
        const r = await api.get(`/pipelines/${editId.value}/workflow-yaml`)
        yamlText.value = r.content || ''
        yamlErrorList.value = []
        yamlEditor?.setValue(yamlText.value)
        return
      }
      const payloadJobs = jobs.value.map((j, i) => ({
        key: j.key || `job_${i + 1}`,
        name: j.name || j.key || `job_${i + 1}`,
        target: j.target || form.target || 'local',
        target_server: j.target_server || '',
        needs: j.needs || [],
        toolchain: { ...tcFromForm(), ...cleanJobTc(j.toolchain) },
        env: j.env || envObjFromForm(),
        artifacts: j.artifacts || form.artifacts,
        steps: serializeJobSteps(j.steps),
        ...(j.checkout !== undefined ? { checkout: j.checkout } : {}),
        ...(j.checkout_mode ? { checkout_mode: j.checkout_mode } : {}),
      }))
      const r = await api.post('/workflows/jobs-to-yaml', { name: form.name || 'workflow', jobs: payloadJobs, inputs: inputsToBackend(form.inputs) })
      yamlText.value = r.yaml
      yamlErrorList.value = []
      yamlEditor?.setValue(r.yaml)
      return
    }
    const single = jobs.value[0]
    const r = await api.post('/workflows/json-to-yaml', {
      name: form.name || 'workflow',
      steps: serializeJobSteps(single?.steps || []),
      toolchain: tcFromForm(),
      env: envObjFromForm(),
      artifacts: form.artifacts,
      target: single?.target || form.target,
      inputs: inputsToBackend(form.inputs),
    })
    yamlText.value = r.yaml
    yamlErrorList.value = []
    yamlEditor?.setValue(r.yaml)
  } catch (e) {
    message.error(errMsg(e))
  }
}

async function applyYaml(showTip = true): Promise<boolean> {
  yamlError.value = ''
  yamlErrorList.value = []
  const isMulti = jobs.value.length > 1 || /^jobs\s*:/m.test(yamlText.value)
  if (isMulti) {
    try {
      const r = await api.post('/workflows/yaml-to-jobs', { yaml: yamlText.value })
      const parsed = r.jobs || []
      if (!parsed.length) { message.error('YAML 中未解析出 jobs'); return false }
      jobs.value = parsed.map((j: any, i: number) => ({
        id: uid('j'),
        key: j.key || j.job_key || `job_${i + 1}`,
        name: j.name || j.key || `任务分支 ${i + 1}`,
        target: j.target || j.target_kind || form.target || 'local',
        target_server: j.target_server || j.server || '',
        needs: Array.isArray(j.needs) ? j.needs : (j.needs ? [String(j.needs)] : []),
        steps: fromBackendSteps(j.steps || []),
        toolchain: j.toolchain,
        env: j.env,
        artifacts: j.artifacts,
        checkout: j.checkout === true ? true : (j.checkout === false ? false : undefined),
        checkout_mode: j.checkout_mode === 'server' || j.checkout_mode === 'node' ? j.checkout_mode : undefined,
      }))
      form.inputs = inputsFromBackend(r.inputs)
      selectedJobId.value = jobs.value[0]?.id || ''
      selectedStepId.value = jobs.value[0]?.steps[0]?.id || ''
      mode.value = 'canvas'
      scheduleDrawDag()
      if (showTip) message.success(`YAML 已应用到泳道画布（${jobs.value.length} 个任务分支）`)
      return true
    } catch (e) {
      yamlError.value = errMsg(e)
      yamlErrorList.value = [errMsg(e)]
      yamlEditor?.setErrors([errMsg(e)])
      message.error(errMsg(e))
      return false
    }
  }
  try {
    const r = await api.post('/workflows/yaml-to-json', { yaml: yamlText.value })
    const mapped = fromBackendSteps(r.steps || [])
    const existing = jobs.value[0]
    jobs.value = [{
      id: existing?.id || uid('j'),
      key: existing?.key || 'main',
      name: existing?.name || '主执行分支',
      target: r.target || existing?.target || form.target || 'local',
      target_server: existing?.target_server || form.target_server || '',
      needs: [],
      steps: mapped,
    }]
    const tc = r.toolchain || {}
    form.jdk = tc.jdk || null; form.maven = tc.maven || null; form.node = tc.node || null; form.rust = tc.rust || null; form.go = tc.go || null
    const ctc: Record<string, string> = {}
    for (const [k, v] of Object.entries(tc)) if (!['jdk', 'maven', 'node', 'rust', 'go'].includes(k) && v) ctc[k] = String(v)
    form.customTc = ctc
    if (r.artifacts) form.artifacts = [...r.artifacts]
    if (r.env) {
      form.envRows = Object.entries(r.env).map(([k, v]) =>
        String(v).startsWith('cred:') ? { key: k, source: 'cred', value: String(v).slice(5) } : { key: k, source: 'plain', value: String(v) }
      )
    }
    if (Array.isArray(r.inputs)) form.inputs = inputsFromBackend(r.inputs)
    selectedJobId.value = jobs.value[0].id
    selectedStepId.value = jobs.value[0].steps[0]?.id || ''
    mode.value = 'canvas'
    scheduleDrawDag()
    if (showTip) message.success(`YAML 已应用到画布（${mapped.length} 个步骤）`)
    return true
  } catch (e) {
    yamlError.value = errMsg(e)
    yamlErrorList.value = [errMsg(e)]
    yamlEditor?.setErrors([errMsg(e)])
    message.error(errMsg(e))
    return false
  }
}

function gotoYamlError(msg: string) {
  yamlEditor?.gotoError(msg)
}

// 仓库 YAML 驱动
const showRepoModal = ref(false)
const repoFiles = ref<any[]>([])
const repoScanning = ref(false)
const chosenRepoFile = ref<any>(null)
const branchOptions = ref<{ label: string; value: string }[]>([])

async function openRepoModal() {
  if (!form.project_id) return message.warning('请先在工作流全局配置里选择所属项目')
  showRepoModal.value = true
  await loadRepoBranches()
  await scanRepoFiles()
}

async function loadRepoBranches() {
  if (!form.project_id) return
  try {
    const r = await api.get(`/projects/${form.project_id}/branches`)
    branchOptions.value = branchOptionsFrom(r)
  } catch { branchOptions.value = [] }
}

async function scanRepoFiles() {
  if (!form.project_id) return
  repoScanning.value = true; chosenRepoFile.value = null
  try {
    const r = await api.get(`/projects/${form.project_id}/repo-workflows`, { branch: form.default_branch || 'main' })
    repoFiles.value = r.files || []
  } catch (e) { message.error(errMsg(e)); repoFiles.value = [] } finally { repoScanning.value = false }
}

async function importRepoFileToCanvas(f: any) {
  showRepoModal.value = false
  yamlText.value = f.content
  await applyYaml(true)
}

function bindRepoFileToCanvas(f: any) {
  form.repo_workflow_path = f.path
  repoReadOnly.value = true
  showRepoModal.value = false
  message.success(`已绑定仓库文件 ${f.path}：保存后每次触发将读取仓库最新 YAML`)
}

// Dry Run 预检
const dryRunOpen = ref(false)
const dryRunning = ref(false)
const dryResult = ref<any>(null)

async function runDryRun() {
  dryRunOpen.value = true; dryRunning.value = true; dryResult.value = null
  try {
    const payload: any = { toolchain: tcFromForm(), target: selectedJob.value?.target || form.target }
    if (mode.value === 'yaml' && yamlText.value.trim()) {
      payload.yaml = yamlText.value
    } else {
      payload.jobs = jobs.value.map((j, i) => ({
        key: j.key || `job_${i + 1}`,
        name: j.name || j.key || `任务分支 ${i + 1}`,
        target: j.target || form.target || 'local',
        server: (j.target_server || '').trim(),
        needs: j.needs || [],
        toolchain: { ...tcFromForm(), ...cleanJobTc(j.toolchain) },
        env: j.env || envObjFromForm(),
        artifacts: j.artifacts || form.artifacts,
        steps: serializeJobSteps(j.steps),
      }))
    }
    const r = await api.post('/workflows/dry-run', payload)
    dryResult.value = r
    yamlEditor?.setErrors(r.errors || [])
    if (r.errors?.length) yamlErrorList.value = r.errors
  } catch (e) {
    dryResult.value = { ok: false, errors: [errMsg(e)], warnings: [], levels: [], job_stages: [], toolchain_report: [] }
    yamlErrorList.value = [errMsg(e)]
  } finally {
    dryRunning.value = false
  }
}

// 保存工作流
async function saveWorkflow(showTip = true): Promise<string | null> {
  if (mode.value === 'yaml') {
    const ok = await applyYaml(false)
    if (!ok) return null
  }
  if (!form.name.trim()) { message.warning('请填写工作流名称'); return null }
  if (!form.project_id) { message.warning('请先到任务区创建项目，再创建工作流'); inspectorTab.value = 'global'; return null }
  if (stageLayout.value.hasCycle) { message.error('检测到 Job 依赖闭环，请先在右侧检查器调整 needs'); return null }
  const multiPlan = jobs.value.length > 1
  if (!multiPlan && !(jobs.value[0]?.steps.length)) { message.warning('画布上至少需要一个步骤'); return null }
  if (form.inputs.some(i => !i.key.trim())) {
    message.warning('有触发参数未填写 KEY（参数名）')
    inspectorTab.value = 'global'
    return null
  }

  saving.value = true
  try {
    const primary = jobs.value[0]
    const payload: any = {
      project_id: form.project_id,
      name: form.name.trim(),
      trigger: form.trigger || 'manual',
      target: primary?.target || form.target || 'local',
      server: (primary?.target_server || form.target_server || '').trim(),
      steps: serializeJobSteps(primary?.steps || []),
      toolchain: tcFromForm(),
      env: envObjFromForm(),
      artifacts: form.artifacts,
      enabled: form.enabled !== false,
      repo_workflow_path: form.repo_workflow_path.trim(),
      concurrency_mode: form.concurrency_mode || 'allow',
      concurrency_group: form.concurrency_group.trim(),
      webhook_branches: form.webhook_branches.trim(),
      inputs: inputsToBackend(form.inputs),
    }
    const persistJobs = multiPlan || jobs.value.some(j => j.checkout !== undefined || j.checkout_mode !== undefined)
    if (persistJobs) {
      const serializedJobs = jobs.value.map((j, i) => ({
        key: j.key || `job_${i + 1}`,
        name: j.name || j.key || `任务分支 ${i + 1}`,
        target: j.target || form.target || 'local',
        target_server: (j.target_server || '').trim(),
        needs: j.needs || [],
        toolchain: { ...tcFromForm(), ...cleanJobTc(j.toolchain) },
        env: j.env || envObjFromForm(),
        artifacts: j.artifacts || form.artifacts,
        steps: serializeJobSteps(j.steps),
        ...(j.checkout !== undefined ? { checkout: j.checkout } : {}),
        ...(j.checkout_mode ? { checkout_mode: j.checkout_mode } : {}),
      }))
      payload.jobs = serializedJobs
      payload.steps = serializedJobs[0]?.steps || []
    } else {
      payload.jobs = []
    }
    let id = editId.value
    if (id) await api.put(`/pipelines/${id}`, payload)
    else { const r = await api.post('/pipelines', payload); id = r.id; editId.value = id }
    markCleanSnapshot()
    if (route.query.new || route.query.clone || route.query.id !== String(id)) {
      router.replace({ path: '/flow-editor', query: { id: String(id) } })
    }
    if (showTip) message.success('工作流已保存')
    loadLists()
    return id
  } catch (e) {
    message.error(errMsg(e))
    return null
  } finally {
    saving.value = false
  }
}

const showRun = ref(false)
async function saveAndOpenRun() {
  const id = await saveWorkflow(false)
  if (id) showRun.value = true
}

// 列表与选项
const agents = ref<any[]>([])
const agentPluginJson = ref('')
async function loadLists() {
  const [p, pr, c, m, sv, ct, ag] = await Promise.all([
    api.get('/pipelines'), api.get('/projects'), api.get('/credentials'),
    api.get('/members'), api.get('/servers'), api.get('/toolchain-types'),
    api.get('/agents').catch(() => []),
  ])
  pipelines.value = p || []; projects.value = pr || []; creds.value = c || []
  members.value = m || []; servers.value = sv || []; customTypes.value = ct || []
  agents.value = ag || []
}

function roleLabel(r: string) { return r === 'admin' ? '管理员' : r === 'member' ? '成员' : r === 'viewer' ? '只读' : r }
const memberOptions = computed(() => members.value.filter((m: any) => m.role !== 'viewer').map((m: any) => ({ label: `${m.username}（${roleLabel(m.role)}）`, value: m.username })))
const sshServerOptions = computed(() => servers.value.filter((s: any) => s.protocol === 'ssh' || s.protocol === 'sftp').map((s: any) => ({ label: `${s.name}（${s.host}:${s.port}）`, value: s.id })))
const agentOptions = computed(() => agents.value.map((a: any) => ({
  label: `${a.name}（${a.online ? '在线' : a.status === 'disabled' ? '已禁用' : '离线'} · ${a.os || '?'}/${a.arch || '?'} · ${a.security_mode === 'plugin_only' ? '仅插件' : '完整'}）`,
  value: a.id,
})))
const allAgentLabels = computed(() => {
  const set = new Set<string>()
  for (const a of agents.value) {
    for (const l of (a.labels || [])) set.add(String(l))
    if (a.os) set.add(String(a.os))
  }
  return Array.from(set)
})
const agentSelectMode = computed<'id' | 'label'>(() => (selectedJob.value?.target_server || '').startsWith('label:') ? 'label' : 'id')
function setAgentSelectMode(mode: 'id' | 'label') {
  if (!selectedJob.value) return
  if (mode === 'label') {
    if (!selectedJob.value.target_server.startsWith('label:')) {
      selectedJob.value.target_server = allAgentLabels.value.length ? `label:${allAgentLabels.value[0]}` : 'label:'
    }
  } else if (selectedJob.value.target_server.startsWith('label:')) {
    selectedJob.value.target_server = agents.value[0]?.id || ''
  }
}
const agentLabelText = computed({
  get: () => (selectedJob.value?.target_server || '').startsWith('label:') ? selectedJob.value!.target_server.slice(6) : '',
  set: (v: string) => { if (selectedJob.value) selectedJob.value.target_server = `label:${v.replace(/，/g, ',')}` },
})
function appendAgentLabel(lb: string) {
  if (!selectedJob.value) return
  const cur = agentLabelText.value.split(',').map(s => s.trim()).filter(Boolean)
  if (!cur.includes(lb)) cur.push(lb)
  agentLabelText.value = cur.join(',')
}
const matchedAgentsForSelectedJob = computed(() => {
  const j = selectedJob.value
  if (!j || j.target !== 'agent') return []
  const sel = (j.target_server || '').trim()
  if (!sel) return []
  if (sel.startsWith('label:')) {
    const wanted = sel.slice(6).split(',').map(s => s.trim().toLowerCase()).filter(Boolean)
    if (!wanted.length) return []
    return agents.value.filter(a => {
      const have = new Set([...(a.labels || []).map((x: string) => x.toLowerCase()), String(a.os || '').toLowerCase(), String(a.arch || '').toLowerCase()])
      return wanted.every(w => have.has(w))
    })
  }
  return agents.value.filter(a => a.id === sel || a.name === sel)
})
const projectCheckoutMode = computed<'server' | 'node'>(() => {
  const p = projects.value.find((x: any) => x.id === form.project_id)
  return p?.checkout_mode === 'node' ? 'node' : 'server'
})
const effectiveJobCheckoutMode = computed<'server' | 'node'>(() => {
  const m = selectedJob.value?.checkout_mode
  return m === 'server' || m === 'node' ? m : projectCheckoutMode.value
})
function jobTargetDetail(job: JobModel): string {
  const tk = job.target || 'local'
  const sel = (job.target_server || '').trim()
  if (tk === 'agent') {
    if (!sel) return ''
    if (sel.startsWith('label:')) return sel
    const hit = agents.value.find((a: any) => a.id === sel || a.name === sel)
    return hit ? hit.name : sel.slice(0, 8)
  }
  if (tk === 'ssh') {
    if (!sel) return ''
    const hit = servers.value.find((s: any) => s.id === sel || s.name === sel)
    return hit ? hit.name : sel.slice(0, 8)
  }
  return ''
}
function onJobTargetChange(job: JobModel, nextTarget: string) {
  const prev = job.target
  job.target = nextTarget
  if (nextTarget !== prev) {
    job.target_server = ''
    if (nextTarget === 'local' || nextTarget === 'docker') {
      job.checkout_mode = undefined
    }
  }
}
const selectedJobOs = computed<string>(() => {
  const j = selectedJob.value
  if (!j) return ''
  if (j.target === 'local') return serverOs.value
  if (j.target === 'agent') {
    const matched = matchedAgentsForSelectedJob.value
    if (!matched.length) return ''
    const osList = Array.from(new Set(matched.map((a: any) => String(a.os || '').toLowerCase()).filter(Boolean)))
    return osList.length === 1 ? osList[0] : ''
  }
  return ''
})
const predictedAutoShell = computed<string>(() => {
  const cmd = selectedStep.value?.cmd || ''
  const line = cmd.split('\n').map(l => l.trim()).find(l => l && (!l.startsWith('#') || l.startsWith('#!'))) || ''
  const low = line.toLowerCase()
  const os = selectedJobOs.value
  if (os === 'windows') {
    let isPosix = low.startsWith('#!/bin/bash') || low.startsWith('#!/bin/sh') || low.startsWith('#!/usr/bin/env bash') || low.startsWith('#!/usr/bin/env sh')
      || ['bash ', 'sh ', 'export ', 'set -e', 'set -u', 'set -o ', 'set -x', 'source ', 'chmod ', 'mkdir -p ', 'rm -rf '].some(p => low.startsWith(p))
    if (!isPosix && line.startsWith('./')) {
      const first = (line.split(/\s+/)[0] || '').replace(/^["']|["']$/g, '').toLowerCase()
      if (!(first.endsWith('.ps1') || first.endsWith('.bat') || first.endsWith('.cmd'))) isPosix = true
    }
    if (isPosix) return 'Bash (Git Bash)'
    if (selectedJob.value?.target === 'local' && serverHasPwsh.value) return 'PowerShell 7 (pwsh)'
    return 'PowerShell'
  }
  if (os) {
    const first = (line.split(/\s+/)[0] || '').replace(/^["']|["']$/g, '').toLowerCase()
    if (first.endsWith('.ps1')) return 'PowerShell 7 (pwsh)'
    return 'Bash'
  }
  return '按目标节点系统自动识别（Windows 默认 PowerShell，Linux/macOS 默认 Bash）'
})
const selectedAgentIsPluginOnly = computed(() => {
  const matched = matchedAgentsForSelectedJob.value
  if (!matched.length) return false
  return matched.every(a => a.security_mode === 'plugin_only')
})
const jobHasShellStep = computed(() => (selectedJob.value?.steps || []).some(s => s.kind === 'shell' || s.kind === 'deploy'))
const availableAgentActions = computed(() => {
  const out: Array<{ label: string; value: string; params: any[]; plugin: string; action: any }> = []
  const seen = new Set<string>()
  for (const a of matchedAgentsForSelectedJob.value) {
    for (const p of (a.capabilities?.plugins || [])) {
      for (const act of (p.actions || [])) {
        const val = `${p.name}:${act.id}`
        if (seen.has(val)) continue
        seen.add(val)
        out.push({ label: `${p.name}:${act.id}（${act.label || act.id}）`, value: val, params: act.params || [], plugin: p.name, action: act })
      }
    }
  }
  return out
})
const selectedPluginActionMeta = computed(() => {
  const aid = selectedStep.value?.action_id || ''
  return availableAgentActions.value.find(x => x.value === aid) || null
})
function onSelectPluginAction(val: string) {
  if (!selectedStep.value) return
  selectedStep.value.action_id = val
  const meta = availableAgentActions.value.find(x => x.value === val)
  if (meta) {
    const pp = { ...(selectedStep.value.plugin_params || {}) }
    for (const p of (meta.params || [])) {
      if (!(p.key in pp) && p.default !== undefined && p.default !== null) pp[p.key] = p.default
    }
    selectedStep.value.plugin_params = pp
  }
}
function ensurePluginParam(key: string) {
  if (!selectedStep.value) return
  if (!selectedStep.value.plugin_params) selectedStep.value.plugin_params = {}
  return selectedStep.value.plugin_params[key]
}
function setPluginParam(key: string, val: any) {
  if (!selectedStep.value) return
  if (!selectedStep.value.plugin_params) selectedStep.value.plugin_params = {}
  selectedStep.value.plugin_params[key] = val
}
watch(() => selectedStep.value?.id, () => {
  const pp = selectedStep.value?.plugin_params
  agentPluginJson.value = pp && Object.keys(pp).length ? JSON.stringify(pp, null, 2) : ''
})
function applyPluginJson() {
  if (!selectedStep.value) return
  const txt = agentPluginJson.value.trim()
  if (!txt) { selectedStep.value.plugin_params = {}; return }
  try {
    const obj = JSON.parse(txt)
    if (obj && typeof obj === 'object' && !Array.isArray(obj)) selectedStep.value.plugin_params = obj
  } catch { /* ignore until valid */ }
}
const uploadServerOptions = computed(() => servers.value.filter((s: any) => s.protocol === 'ssh' || s.protocol === 'sftp' || s.protocol === 'ftp').map((s: any) => ({ label: `${s.name}（${s.protocol === 'ftp' ? 'FTP' : 'SFTP'} ${s.host}:${s.port}）`, value: s.id })))
const credOptions = computed(() => creds.value.map((c: any) => ({ label: `${c.name}（${c.kind || 'secret'}）`, value: c.id || c.name })))
const projectName = computed(() => projects.value.find((p: any) => p.id === form.project_id)?.name || '未指定')

function loadFromPipeline(p: any) {
  editId.value = p.id
  const pr = projects.value.find((x: any) => x.id === p.project_id) || {}
  Object.assign(form, {
    name: p.name,
    project_id: p.project_id,
    default_branch: pr.default_branch || 'main',
    trigger: p.trigger_kind || 'manual',
    target: p.target_kind || 'local',
    target_server: p.target_server || '',
    jdk: p.toolchain?.jdk || null,
    maven: p.toolchain?.maven || null,
    node: p.toolchain?.node || null,
    rust: p.toolchain?.rust || null,
    go: p.toolchain?.go || null,
    artifacts: [...(p.artifacts || [])],
    enabled: p.enabled !== false,
    repo_workflow_path: p.repo_workflow_path || '',
    concurrency_mode: p.concurrency_mode || 'allow',
    concurrency_group: p.concurrency_group || '',
    webhook_branches: p.webhook_branches || '',
  })
  const ctc: Record<string, string> = {}
  for (const [k, v] of Object.entries(p.toolchain || {})) {
    if (!['jdk', 'maven', 'node', 'rust', 'go'].includes(k) && v) ctc[k] = String(v)
  }
  form.customTc = ctc
  form.envRows = Object.entries(p.env || {}).map(([k, v]) =>
    String(v).startsWith('cred:') ? { key: k, source: 'cred', value: String(v).slice(5) } : { key: k, source: 'plain', value: String(v) }
  )
  form.inputs = inputsFromBackend(p.inputs)

  if (Array.isArray(p.jobs) && p.jobs.length > 0) {
    jobs.value = p.jobs.map((j: any, i: number) => ({
      id: uid('j'),
      key: j.key || j.job_key || `job_${i + 1}`,
      name: j.name || j.key || `任务分支 ${i + 1}`,
      target: j.target || j.target_kind || form.target || 'local',
      target_server: j.target_server || j.server || '',
      needs: Array.isArray(j.needs) ? [...j.needs] : (j.needs ? [String(j.needs)] : []),
      steps: fromBackendSteps(j.steps || []),
      toolchain: j.toolchain,
      env: j.env,
      artifacts: j.artifacts,
      checkout: j.checkout === true ? true : (j.checkout === false ? false : undefined),
      checkout_mode: j.checkout_mode === 'server' || j.checkout_mode === 'node' ? j.checkout_mode : undefined,
    }))
  } else {
    jobs.value = [{
      id: uid('j'),
      key: 'main',
      name: '主执行分支',
      target: form.target || 'local',
      target_server: form.target_server || '',
      needs: [],
      steps: fromBackendSteps(p.steps || []),
    }]
  }
  selectedJobId.value = jobs.value[0]?.id || ''
  selectedStepId.value = jobs.value[0]?.steps[0]?.id || ''
  inspectorTab.value = selectedStepId.value ? 'step' : 'job'
}

// 键盘快捷键与离页保护
function onKeydown(e: KeyboardEvent) {
  const mod = e.metaKey || e.ctrlKey
  if (mod && e.key.toLowerCase() === 's') { e.preventDefault(); saveWorkflow(true); return }
  if (mod && e.key.toLowerCase() === 'z' && !e.shiftKey) {
    const tag = (e.target as HTMLElement)?.tagName
    if (!['INPUT', 'TEXTAREA'].includes(tag)) { e.preventDefault(); undoCanvas() }
    return
  }
  if (mod && (e.key.toLowerCase() === 'y' || (e.shiftKey && e.key.toLowerCase() === 'z'))) {
    const tag = (e.target as HTMLElement)?.tagName
    if (!['INPUT', 'TEXTAREA'].includes(tag)) { e.preventDefault(); redoCanvas() }
    return
  }
  if (e.key === 'Escape') {
    if (ctx.show) closeCtx()
    if (picker.open) closeInsertPicker()
  }
}

function onWindowResizeCloseCtx() {
  closeCtx()
  scheduleDrawDag()
}

function onBeforeUnload(e: BeforeUnloadEvent) {
  if (dirty.value) { e.preventDefault(); e.returnValue = '' }
}

onBeforeRouteLeave(async () => {
  if (!dirty.value) return true
  return await confirmDialog(dialog, {
    title: '存在未保存的修改',
    content: '离开当前页面将丢失尚未保存的工作流编辑，确认离开吗？',
    positiveText: '放弃并离开',
    negativeText: '留下继续编辑',
  })
})

let flowMountedReady = false

async function applyRouteWorkflow() {
  readyForDirty.value = false
  editId.value = null
  mode.value = 'canvas'
  jobs.value = []
  undoStack.value = []
  redoStack.value = []
  yamlText.value = ''
  yamlError.value = ''
  yamlErrorList.value = []
  Object.assign(form, {
    name: '',
    default_branch: 'main',
    target: 'local',
    target_server: '',
    trigger: 'manual',
    repo_workflow_path: '',
    concurrency_mode: 'allow',
    concurrency_group: '',
    webhook_branches: '',
    jdk: null,
    maven: null,
    node: null,
    rust: null,
    go: null,
    customTc: {},
    envRows: [],
    artifacts: [],
    inputs: [],
  })

  if (route.query.id || route.query.clone) {
    const key = route.query.id || route.query.clone
    const p = pipelines.value.find((x: any) => x.id === key)
    if (p) {
      loadFromPipeline(p)
      if (route.query.clone) { editId.value = null; form.name = `${p.name} - 副本` }
    }
  }
  if (!jobs.value.length) {
    const firstP = (route.query.project_id && projects.value.find((x: any) => x.id === route.query.project_id)) || projects.value[0]
    if (firstP) Object.assign(form, { project_id: firstP.id, default_branch: firstP.default_branch || 'main' })
    form.name = String(route.query.name || '新建工作流')
    const b = createTypedStep('shell'); b.name = '构建打包'; b.cmd = 'bash build.sh'
    const d = createTypedStep('deploy'); d.name = '发布部署'; d.cmd = 'bash deploy.sh'
    jobs.value = [{
      id: uid('j'),
      key: 'build_deploy',
      name: '构建与发布',
      target: 'local',
      target_server: '',
      needs: [],
      steps: [b, d],
    }]
    selectedJobId.value = jobs.value[0].id
    selectedStepId.value = b.id
    inspectorTab.value = 'step'
  }

  const targetNode = String(route.query.node || '')
  if (targetNode) {
    for (const j of jobs.value) {
      const hit = j.steps.find(s => s.id === targetNode || s.name === targetNode)
      if (hit) {
        selectedJobId.value = j.id
        selectedStepId.value = hit.id
        inspectorTab.value = 'step'
        break
      }
    }
  }

  if (!branchOptions.value.length) loadRepoBranches().catch(() => {})
  loadNodeOffsets()
  await nextTick()
  if (stageWrapRef.value) {
    resizeObs?.disconnect()
    resizeObs = new ResizeObserver(scheduleDrawDag)
    resizeObs.observe(stageWrapRef.value)
  }
  fitCanvasToView(true)
  scheduleDrawDag()
  markCleanSnapshot()
}

watch(
  () => [route.query.id, route.query.clone, route.query.new, route.query.project_id, route.query.name] as const,
  async ([qId, qClone, qNew]) => {
    if (!flowMountedReady) return
    if (qId && String(qId) === editId.value && !qClone && !qNew) return
    await applyRouteWorkflow()
  },
)

onMounted(async () => {
  readyForDirty.value = false
  window.addEventListener('keydown', onKeydown)
  window.addEventListener('beforeunload', onBeforeUnload)
  window.addEventListener('resize', onWindowResizeCloseCtx)
  document.addEventListener('click', closeCtx)

  api.get('/targets').then(r => {
    localProbe.value = r.local_probe || {}
    if (r.server_os) serverOs.value = String(r.server_os).toLowerCase()
    serverHasPwsh.value = !!r.has_pwsh
    const dv: Record<string, string[]> = {}
    for (const i of (r.local_toolchains || [])) (dv[i.tool] ||= []).push(i.version)
    detectedByTool.value = dv
  }).catch(() => {})

  await loadLists()
  await applyRouteWorkflow()
  flowMountedReady = true
  window.addEventListener('keydown', onSpaceKeyDown)
  window.addEventListener('keyup', onSpaceKeyUp)
  markCleanSnapshot()
  readyForDirty.value = true
})

onBeforeUnmount(() => {
  yamlEditor?.dispose()
  yamlEditor = null
  resizeObs?.disconnect()
  if (rafId !== null) cancelAnimationFrame(rafId)
  window.removeEventListener('keydown', onKeydown)
  window.removeEventListener('keydown', onSpaceKeyDown)
  window.removeEventListener('keyup', onSpaceKeyUp)
  activeNodeDragCleanup?.()
  aiResizeCleanup?.()
  onCanvasPanUp()
  window.removeEventListener('beforeunload', onBeforeUnload)
  window.removeEventListener('resize', onWindowResizeCloseCtx)
  document.removeEventListener('click', closeCtx)
})
</script>

<template>
  <div class="studio">
    <!-- 顶部工作台工具栏 -->
    <div class="studio-bar">
      <button type="button" class="tb-icon-btn" title="返回任务区" @click="router.push('/pipelines')">
        <ArrowLeft :size="16" :stroke-width="1.8" />
      </button>
      <n-input v-model:value="form.name" size="small" class="wf-title-input" placeholder="输入工作流名称" />
      <n-tag size="small" :bordered="false" type="info">{{ projectName }}</n-tag>
      <n-tag v-if="dirty" size="tiny" type="warning" :bordered="false">未保存</n-tag>
      <n-tag v-else size="tiny" type="success" :bordered="false">已同步</n-tag>

      <n-divider vertical />
      <n-radio-group :value="mode" size="small" @update:value="(v: 'canvas' | 'yaml') => switchMode(v)">
        <n-radio-button value="canvas">画布编排</n-radio-button>
        <n-radio-button value="yaml">YAML 源码</n-radio-button>
      </n-radio-group>

      <div class="spacer"></div>
      <div class="tb-group">
        <button type="button" class="tb-icon-btn" :disabled="!undoStack.length" title="撤销 (Ctrl/Cmd+Z)" @click="undoCanvas">
          <Undo2 :size="15" :stroke-width="1.8" />
        </button>
        <button type="button" class="tb-icon-btn" :disabled="!redoStack.length" title="重做 (Ctrl/Cmd+Y)" @click="redoCanvas">
          <Redo2 :size="15" :stroke-width="1.8" />
        </button>
      </div>
      <n-divider vertical />
      <n-button size="small" secondary @click="openRepoModal">仓库 YAML</n-button>
      <n-button size="small" secondary @click="runDryRun">预检</n-button>
      <n-button size="small" :loading="saving" title="保存 (Ctrl/Cmd+S)" @click="saveWorkflow(true)">
        <template #icon><Save :size="13.5" /></template>
        保存
      </n-button>
      <n-button size="small" type="primary" :loading="saving" @click="saveAndOpenRun">
        <template #icon><Play :size="13" /></template>
        保存并试跑
      </n-button>
      <n-divider vertical />
      <n-dropdown trigger="click" placement="bottom-end" :options="styleDropdownOptions" @select="onSelectStyle">
        <button type="button" class="tb-icon-btn" title="切换界面风格">
          <Palette :size="15" :stroke-width="1.8" />
        </button>
      </n-dropdown>
      <button type="button" class="tb-icon-btn" :title="uiPrefs.theme === 'dark' ? '切换亮色模式' : '切换暗色模式'" @click="toggleTheme">
        <Sun v-if="uiPrefs.theme === 'dark'" :size="15" :stroke-width="1.8" />
        <Moon v-else :size="15" :stroke-width="1.8" />
      </button>
      <button
        type="button"
        class="tb-icon-btn"
        :class="{ active: !inspectorCollapsed && rightPaneMode === 'ai' }"
        :title="!inspectorCollapsed && rightPaneMode === 'ai' ? '关闭 AI 助手' : '打开 AI 助手'"
        @click="toggleAiAssistant"
      >
        <Sparkles :size="15" :stroke-width="1.8" />
      </button>
      <button
        v-if="mode === 'canvas' || rightPaneMode === 'ai'"
        type="button"
        class="tb-icon-btn"
        :title="inspectorCollapsed ? '展开右侧面板' : '收起右侧面板'"
        @click="toggleRightPaneCollapse"
      >
        <PanelRightOpen v-if="inspectorCollapsed" :size="15" :stroke-width="1.8" />
        <PanelRightClose v-else :size="15" :stroke-width="1.8" />
      </button>
    </div>

    <!-- 仓库 YAML 驱动冲突提示栏 -->
    <div v-if="form.repo_workflow_path.trim()" class="repo-banner">
      <div class="repo-banner-text">
        <AlertTriangle :size="14" :stroke-width="2" />
        <b>仓库 YAML 驱动中</b>
        <span>当前绑定 <code class="kf-mono">{{ form.repo_workflow_path }}</code>，触发时将优先读取仓库最新文件。</span>
      </div>
      <div class="kf-flex">
        <n-button size="tiny" secondary @click="repoReadOnly = !repoReadOnly">
          {{ repoReadOnly ? '解锁本地试编辑' : '切为只读预览' }}
        </n-button>
        <n-button size="tiny" type="warning" @click="form.repo_workflow_path = ''; repoReadOnly = false; message.success('已解绑仓库 YAML，保存后转为平台画布托管')">
          解绑转为平台托管
        </n-button>
      </div>
    </div>

    <!-- 三栏工作台主体 -->
    <div class="studio-body">
      <template v-if="mode === 'canvas'">
        <!-- 左栏：可折叠 9 类节点库 -->
        <aside class="palette-pane" :class="{ collapsed: paletteCollapsed }">
          <div class="palette-hd">
            <span v-if="!paletteCollapsed" class="palette-title">节点库</span>
            <button type="button" class="tb-icon-btn" @click="paletteCollapsed = !paletteCollapsed" :title="paletteCollapsed ? '展开节点库' : '折叠节点库'">
              <PanelLeftOpen v-if="paletteCollapsed" :size="14" :stroke-width="1.8" />
              <PanelLeftClose v-else :size="14" :stroke-width="1.8" />
            </button>
          </div>
          <template v-if="!paletteCollapsed">
            <div class="palette-scroll">
              <div v-for="grp in PALETTE_GROUPS" :key="grp" class="palette-group">
                <div class="palette-grp-label">{{ grp }}</div>
                <div class="palette-list">
                  <div
                    v-for="[kind, meta] in Object.entries(NODE_META).filter(([, m]) => m.group === grp)"
                    :key="kind"
                    :draggable="!isReadOnly"
                    class="palette-item"
                    :class="{ disabled: isReadOnly }"
                    :style="{ '--node-accent': meta.color }"
                    @dragstart="onPaletteDragStart(kind, $event)"
                    @dragend="clearStepDrag()"
                    @click="onPaletteClick(kind)"
                  >
                    <span class="palette-dot" :style="{ background: meta.color }"></span>
                    <span class="palette-item-label">{{ meta.label }}</span>
                    <Plus :size="12" class="palette-plus" />
                  </div>
                </div>
              </div>
            </div>
            <div class="palette-foot">
              <n-button block size="small" dashed type="primary" :disabled="isReadOnly" @click="addJobBranch()">
                <template #icon><Plus :size="13" /></template>
                新建任务分支 (Job)
              </n-button>
            </div>
          </template>
        </aside>

        <!-- 中栏：按 needs 分列的多 Job 并行 DAG 泳道画布（外层 shell 承载右下角缩放条） -->
        <div class="canvas-shell">
          <main
            ref="canvasPaneRef"
            class="canvas-pane"
            :class="{ 'space-pan': spaceHeld, panning: isPanning }"
            @wheel="onCanvasWheel"
            @mousedown="onCanvasPointerDown"
            @scroll="closeCtx"
            @contextmenu.prevent="openCanvasCtx($event)"
          >
            <div v-if="showEmptyCanvasAiCta" class="canvas-ai-cta">
              <Sparkles :size="13.5" class="canvas-ai-cta-ico" />
              <span>不想从零拖拽？</span>
              <button type="button" class="canvas-ai-cta-btn" @click="openAiAssistant">用 AI 一句话生成工作流</button>
            </div>
            <div v-if="stageLayout.hasCycle" class="canvas-alerts">
              <div class="cycle-pill">
                <AlertTriangle :size="13" />
                <span>检测到 Job 依赖闭环，请在右侧「当前分支」检查器中调整 needs</span>
              </div>
            </div>

            <div
              class="dag-scale-box"
              :style="{ width: Math.ceil(svgSize.width * canvasScale) + 'px', height: Math.ceil(svgSize.height * canvasScale) + 'px' }"
            >
              <div
                ref="stageWrapRef"
                class="dag-stage-wrap"
                :style="{ transform: `scale(${canvasScale})`, transformOrigin: 'top left' }"
              >
                <!-- 实时 SVG 贝塞尔连线层 -->
                <svg
                  class="dag-svg"
                  :width="svgSize.width"
                  :height="svgSize.height"
                  :viewBox="`0 0 ${svgSize.width} ${svgSize.height}`"
                >
                  <defs>
                    <marker id="dag-arrow" viewBox="0 0 10 10" refX="8.5" refY="5" markerWidth="6" markerHeight="6" orient="auto-start-reverse">
                      <path d="M 0 1.5 L 10 5 L 0 8.5 z" style="fill: var(--kf-border-strong)" />
                    </marker>
                    <marker id="dag-arrow-active" viewBox="0 0 10 10" refX="8.5" refY="5" markerWidth="6.5" markerHeight="6.5" orient="auto-start-reverse">
                      <path d="M 0 1.5 L 10 5 L 0 8.5 z" style="fill: var(--kf-primary)" />
                    </marker>
                  </defs>
                  <g v-for="e in dagEdges" :key="e.id">
                    <path v-if="e.active" :d="e.d" fill="none" style="stroke: var(--kf-primary-soft)" stroke-width="6" stroke-linecap="round" />
                    <path
                      :d="e.d"
                      fill="none"
                      :style="{ stroke: e.active ? 'var(--kf-primary)' : 'var(--kf-border-strong)' }"
                      :stroke-width="e.active ? 2 : 1.5"
                      :class="{ 'dag-edge-active': e.active }"
                      :marker-end="e.active ? 'url(#dag-arrow-active)' : 'url(#dag-arrow)'"
                    />
                  </g>
                </svg>

            <!-- 拓扑列布局 -->
            <div class="dag-row">
              <!-- 开始节点 -->
              <div
                data-dag-node
                class="terminal-node start-node"
                :class="{ 'is-dragging': draggingNodeKey === '__start__' }"
                :style="nodeOffsetStyle('__start__')"
                title="拖拽自由移动 · 右键快捷菜单"
                @mousedown="onNodeDragStart('__start__', $event)"
                @contextmenu.prevent.stop="openTerminalCtx('__start__', $event)"
              >
                <span>开始</span>
                <span data-port-out="__start__" class="dag-port active port-right"></span>
              </div>

              <!-- Stage 列 -->
              <div v-for="(colJobs, stageIdx) in stageLayout.stages" :key="stageIdx" class="stage-col">
                <div class="stage-col-hd">
                  <span class="stage-badge" :class="{ parallel: colJobs.length > 1 }">
                    Stage {{ stageIdx + 1 }}{{ colJobs.length > 1 ? ` · 并行 ${colJobs.length}` : stageIdx === 0 ? ' · 入口' : stageIdx === stageLayout.stages.length - 1 ? ' · 汇合' : '' }}
                  </span>
                  <button v-if="!isReadOnly" type="button" class="stage-add-btn" @click="addParallelInStage(stageIdx)">
                    + 并行分支
                  </button>
                </div>

                <!-- 单个 Job 泳道容器 -->
                <div
                  v-for="job in colJobs"
                  :key="job.id"
                  data-dag-node
                  class="job-lane"
                  :class="{
                    selected: selectedJobId === job.id,
                    ring: inspectorTab === 'job' && selectedJobId === job.id,
                    'drag-over': dragOverJobId === job.id,
                    'is-dragging': draggingNodeKey === job.key,
                  }"
                  :style="nodeOffsetStyle(job.key)"
                  @dragover.prevent="dragOverJobId = job.id"
                  @dragleave="dragOverJobId === job.id && (dragOverJobId = null)"
                  @drop="onJobDrop(job.id, $event)"
                  @contextmenu.prevent.stop="openJobCtx(job, stageIdx, $event)"
                >
                  <span :data-port-in="job.key" class="dag-port lane-port-in" :class="{ active: selectedJobId === job.id }"></span>
                  <span :data-port-out="job.key" class="dag-port lane-port-out" :class="{ active: selectedJobId === job.id }"></span>

                  <!-- 泳道头部 -->
                  <div class="job-lane-hd" title="按住拖拽自由移动（不影响流程依赖）" @mousedown="onNodeDragStart(job.key, $event)" @click="selectJob(job)">
                    <GripVertical :size="13" class="lane-grip" />
                    <div class="job-lane-meta">
                      <div class="job-lane-title-row">
                        <b class="job-lane-name">{{ job.name }}</b>
                        <span class="job-target-pill">{{ job.target || 'local' }}<template v-if="jobTargetDetail(job)"> · {{ jobTargetDetail(job) }}</template></span>
                      </div>
                      <div class="job-lane-sub kf-mono">
                        <span>job: {{ job.key }}</span>
                        <span v-if="job.needs?.length" class="needs-pill">needs: {{ job.needs.join(', ') }}</span>
                        <span v-if="job.checkout === false" class="job-meta-pill">免拉代码</span>
                        <span v-else-if="(job.target === 'agent' || job.target === 'ssh') && (job.checkout_mode || projectCheckoutMode) === 'node'" class="job-meta-pill">节点自拉</span>
                      </div>
                    </div>
                    <button
                      v-if="jobs.length > 1 && !isReadOnly"
                      type="button"
                      class="lane-del-btn"
                      title="删除分支"
                      @click.stop="deleteJobBranch(job)"
                    >×</button>
                  </div>

                  <!-- 泳道内步骤列表 -->
                  <div class="job-lane-body">
                    <template v-for="(step, si) in job.steps" :key="step.id">
                      <div v-if="si > 0" class="step-edge">
                        <div class="step-edge-line" :class="{ off: isStepDisabled(step) || isStepDisabled(job.steps[si - 1]) }"></div>
                        <button
                          v-if="!isReadOnly"
                          type="button"
                          class="edge-insert-btn"
                          title="点击选择并插入节点"
                          @click="openInsertPicker(job.id, si, $event)"
                        >+</button>
                      </div>

                      <div
                        class="step-row"
                        :class="{ first: si === 0, last: si === job.steps.length - 1 }"
                        :style="{ '--node-accent': NODE_META[step.kind]?.color || 'var(--kf-primary)' }"
                      >
                      <span
                        class="step-rail-dot kf-num"
                        :class="{ selected: inspectorTab === 'step' && selectedStepId === step.id, disabled: isStepDisabled(step) }"
                        @click.stop="selectStep(job, step)"
                      >{{ si + 1 }}</span>
                      <div
                        class="step-card"
                        :draggable="!isReadOnly"
                        :class="{
                          selected: inspectorTab === 'step' && selectedStepId === step.id,
                          disabled: isStepDisabled(step),
                          'is-step-dragging': draggingStep?.stepId === step.id,
                          'drop-before': stepDropTarget?.jobId === job.id && stepDropTarget?.index === si,
                          'drop-after': stepDropTarget?.jobId === job.id && stepDropTarget?.index === si + 1 && si === job.steps.length - 1,
                        }"
                        @click.stop="selectStep(job, step)"
                        @contextmenu.prevent.stop="openStepCtx(job, si, $event)"
                        @dragstart="onStepDragStart(job.id, step.id, $event)"
                        @dragover.prevent.stop="onStepDragOver(job.id, si, $event)"
                        @drop.prevent.stop="onStepDrop(job.id, $event)"
                        @dragend="clearStepDrag()"
                      >
                        <div
                          class="step-card-hd"
                          :class="{ disabled: isStepDisabled(step) }"
                          :style="{ '--node-accent': NODE_META[step.kind]?.color || 'var(--kf-primary)' }"
                        >
                          <GripVertical v-if="!isReadOnly" :size="11.5" class="step-grip" />
                          <span class="step-kind-label">{{ NODE_META[step.kind]?.label || step.kind }}</span>
                          <div v-if="!isReadOnly" class="step-quick-actions" @click.stop>
                            <button v-if="si > 0" type="button" title="上移" @click="moveStep(job, si, -1)"><ArrowUp :size="11" /></button>
                            <button v-if="si < job.steps.length - 1" type="button" title="下移" @click="moveStep(job, si, 1)"><ArrowDown :size="11" /></button>
                            <button type="button" title="复制步骤" @click="duplicateStep(job, si)"><Copy :size="10.5" /></button>
                            <button type="button" :class="isStepDisabled(step) ? 'act-enable' : 'act-disable'" @click="toggleStepDisabled(step)">
                              {{ isStepDisabled(step) ? '启用' : '禁用' }}
                            </button>
                            <button type="button" class="act-del" title="删除步骤" @click="deleteStep(job, si)"><X :size="11" /></button>
                          </div>

                        </div>

                        <div class="step-card-body">
                          <div class="step-name" :class="{ strike: isStepDisabled(step) }">{{ step.name || '未命名步骤' }}</div>
                          <div class="step-summary kf-mono">{{ stepSummary(step) }}</div>
                          <div class="step-badges">
                            <span v-if="(step.kind === 'shell' || step.kind === 'deploy') && step.shell" class="s-badge">{{ step.shell }}</span>
                            <span v-if="isStepDisabled(step)" class="s-badge disabled-badge">已禁用 · 跳过</span>
                            <span v-else-if="step.if_expr" class="s-badge if-badge">if</span>
                            <span v-if="step.timeout_secs" class="s-badge">{{ step.timeout_secs >= 60 ? `${Math.round(step.timeout_secs / 60)}m` : `${step.timeout_secs}s` }}</span>
                            <span v-if="step.retries" class="s-badge">重试 {{ step.retries }}</span>
                            <span v-if="step.continue_on_error" class="s-badge warn-badge">容错</span>
                          </div>
                        </div>
                      </div>
                      </div>
                    </template>

                    <div v-if="!job.steps.length" class="lane-empty">拖拽左侧节点到此泳道</div>

                    <button
                      v-if="!isReadOnly"
                      type="button"
                      class="append-step-btn"
                      @click="openInsertPicker(job.id, job.steps.length, $event)"
                    >+ 选择并追加步骤</button>
                  </div>
                </div>
              </div>

              <!-- 结束节点 -->
              <div
                data-dag-node
                class="terminal-node end-node"
                :class="{ 'is-dragging': draggingNodeKey === '__end__' }"
                :style="nodeOffsetStyle('__end__')"
                title="拖拽自由移动 · 右键快捷菜单"
                @mousedown="onNodeDragStart('__end__', $event)"
                @contextmenu.prevent.stop="openTerminalCtx('__end__', $event)"
              >
                <span data-port-in="__end__" class="dag-port port-left"></span>
                <span>结束</span>
              </div>
              </div>
            </div>
            </div>
          </main>

          <!-- 右下角缩放与提示工具栏（不遮挡画布中心） -->
          <div class="canvas-dock">
            <button type="button" class="dock-btn" title="缩小 (Ctrl/Cmd + 滚轮)" @click="zoomCanvas(-0.1)">
              <ZoomOut :size="14" :stroke-width="1.8" />
            </button>
            <span class="dock-scale kf-num">{{ Math.round(canvasScale * 100) }}%</span>
            <button type="button" class="dock-btn" title="放大 (Ctrl/Cmd + 滚轮)" @click="zoomCanvas(0.1)">
              <ZoomIn :size="14" :stroke-width="1.8" />
            </button>
            <span class="dock-sep" />
            <button type="button" class="dock-btn dock-fit" title="适应画布宽度" @click="fitCanvasToView(false)">
              <Maximize2 :size="13" :stroke-width="1.8" />
              <span>适应</span>
            </button>
            <template v-if="hasCustomOffsets">
              <span class="dock-sep" />
              <button type="button" class="dock-btn dock-fit" title="复位全部节点位置" @click="resetAllNodeOffsets">
                <RotateCcw :size="12.5" :stroke-width="1.8" />
                <span>复位</span>
              </button>
            </template>
            <span class="dock-sep" />
            <n-popover trigger="click" placement="top-end">
              <template #trigger>
                <button type="button" class="dock-btn" title="画布操作提示">
                  <HelpCircle :size="14" :stroke-width="1.8" />
                </button>
              </template>
              <div class="dock-help">
                • <b>拖拽分支头部 / 起止节点</b> 可自由排版（不改动流程）<br />
                • <b>拖拽步骤卡片</b> 可调序或跨分支移动<br />
                • <b>右键画布、分支或步骤</b> 打开快捷菜单<br />
                • <b>空格 + 拖拽</b> 或 <b>鼠标中键</b> 平移画布<br />
                • <b>Ctrl/⌘ + 滚轮</b> 缩放视图
              </div>
            </n-popover>
          </div>
        </div>

        <!-- 右栏：可折叠三段式检查器（工作流全局 | 当前分支 | 当前步骤） -->
        <aside v-show="!inspectorCollapsed && rightPaneMode === 'inspector'" class="inspector-pane">
          <div class="insp-ctx-bar">
            <span class="insp-ctx-text" :title="inspectorContextLabel">{{ inspectorContextLabel }}</span>
            <button type="button" class="insp-close-btn" title="收起属性面板" @click="inspectorCollapsed = true">
              <X :size="14" />
            </button>
          </div>
          <div class="insp-tabs">
            <button type="button" :class="{ active: inspectorTab === 'global' }" @click="inspectorTab = 'global'">工作流全局</button>
            <button type="button" :class="{ active: inspectorTab === 'job' }" @click="inspectorTab = 'job'">当前分支</button>
            <button type="button" :class="{ active: inspectorTab === 'step' }" @click="inspectorTab = 'step'">当前步骤</button>
          </div>

          <div class="insp-scroll">
            <!-- Tab 3: 当前步骤 -->
            <template v-if="inspectorTab === 'step'">
              <template v-if="selectedStep && selectedJob">
                <n-form label-placement="top" size="small">
                  <n-form-item label="步骤名称">
                    <n-input v-model:value="selectedStep.name" :disabled="isReadOnly" size="small" />
                  </n-form-item>
                  <n-form-item label="节点类型（9 类全量）">
                    <n-select
                      v-model:value="selectedStep.kind"
                      :disabled="isReadOnly"
                      size="small"
                      :options="Object.entries(NODE_META).map(([k, v]) => ({ label: `${v.label} (${k})`, value: k }))"
                    />
                  </n-form-item>

                  <n-form-item v-if="selectedStep.kind === 'shell' || selectedStep.kind === 'deploy'" label="执行命令 (run)">
                    <n-input
                      v-model:value="selectedStep.cmd"
                      :disabled="isReadOnly"
                      type="textarea"
                      :autosize="{ minRows: 3, maxRows: 12 }"
                      class="kf-mono"
                      size="small"
                      placeholder="bash build.sh"
                      @focus="lastFocusedField = 'cmd'"
                    />
                  </n-form-item>
                  <n-form-item v-if="(selectedStep.kind === 'shell' || selectedStep.kind === 'deploy') && (selectedJob.target === 'agent' || selectedJob.target === 'local')" label="Shell 解释器">
                    <div style="width:100%">
                      <n-select
                        :value="selectedStep.shell || ''"
                        :disabled="isReadOnly"
                        clearable
                        size="small"
                        placeholder="自动识别（Windows 自动识别 PowerShell/Bash，Linux/macOS 默认 Bash）"
                        :options="[
                          { label: '自动识别 (auto)', value: '' },
                          { label: 'Bash', value: 'bash' },
                          { label: 'PowerShell', value: 'powershell' },
                          { label: 'PowerShell 7 (pwsh)', value: 'pwsh' },
                          { label: 'CMD（仅 Windows）', value: 'cmd', disabled: !!selectedJobOs && selectedJobOs !== 'windows' },
                        ]"
                        @update:value="(v: string | null) => (selectedStep!.shell = v || '')"
                      />
                      <div v-if="!selectedStep.shell" class="kf-muted" style="margin-top:4px;font-size:11px">
                        自动识别预判：将按 {{ predictedAutoShell }} 执行
                      </div>
                    </div>
                  </n-form-item>
                  <n-alert v-if="(selectedStep.kind === 'shell' || selectedStep.kind === 'deploy') && selectedJob.target === 'agent' && selectedAgentIsPluginOnly" type="warning" size="small" style="margin-bottom:10px">
                    目标探针处于「仅插件白名单」模式，禁止执行 Shell/部署脚本，请改用「探针插件 / 预授权动作」节点。
                  </n-alert>
                  <n-form-item v-if="selectedStep.kind === 'health_check'" label="健康检查 URL">
                    <n-input v-model:value="selectedStep.base_url" :disabled="isReadOnly" size="small" @focus="lastFocusedField = 'cmd'" />
                  </n-form-item>
                  <n-form-item v-if="selectedStep.kind === 'health_check'" label="systemd 服务（可空）">
                    <n-input v-model:value="selectedStep.services" :disabled="isReadOnly" size="small" />
                  </n-form-item>
                  <n-form-item v-if="selectedStep.kind === 'run_tests'" label="API 测试 base_url">
                    <n-input v-model:value="selectedStep.base_url" :disabled="isReadOnly" size="small" @focus="lastFocusedField = 'cmd'" />
                  </n-form-item>
                  <template v-if="selectedStep.kind === 'ai_api_test'">
                    <n-form-item label="OpenAPI 路径">
                      <n-input v-model:value="selectedStep.openapi" :disabled="isReadOnly" size="small" placeholder="openapi.yaml" />
                    </n-form-item>
                    <n-form-item label="测试目标 base_url">
                      <n-input v-model:value="selectedStep.base_url" :disabled="isReadOnly" size="small" @focus="lastFocusedField = 'cmd'" />
                    </n-form-item>
                  </template>
                  <template v-if="selectedStep.kind === 'remote_action'">
                    <n-form-item label="探针插件动作 / action_id">
                      <n-select
                        v-if="selectedJob.target === 'agent' && availableAgentActions.length"
                        :value="selectedStep.action_id"
                        :disabled="isReadOnly"
                        size="small"
                        filterable
                        tag
                        :options="availableAgentActions"
                        placeholder="选择探针插件动作或手动输入"
                        @update:value="onSelectPluginAction"
                      />
                      <n-input v-else v-model:value="selectedStep.action_id" :disabled="isReadOnly" size="small" class="kf-mono" placeholder="如：demo-deploy:deploy" />
                    </n-form-item>
                    <template v-if="selectedPluginActionMeta && selectedPluginActionMeta.params.length">
                      <n-form-item v-for="p in selectedPluginActionMeta.params" :key="p.key" :label="`${p.label || p.key}${p.required ? ' *' : ''}`">
                        <n-switch v-if="p.type === 'boolean'" :value="!!ensurePluginParam(p.key)" :disabled="isReadOnly" @update:value="(v: boolean) => setPluginParam(p.key, v)" />
                        <n-input-number v-else-if="p.type === 'number'" :value="ensurePluginParam(p.key) !== undefined ? Number(ensurePluginParam(p.key)) : null" :disabled="isReadOnly" size="small" style="width:100%" @update:value="(v: number | null) => setPluginParam(p.key, v)" />
                        <n-input v-else :value="String(ensurePluginParam(p.key) ?? '')" :disabled="isReadOnly" size="small" class="kf-mono" :placeholder="p.description || p.key" @focus="lastFocusedField = 'plugin_param:' + p.key" @update:value="(v: string) => setPluginParam(p.key, v)" />
                      </n-form-item>
                    </template>
                    <n-form-item v-else-if="selectedJob.target === 'agent'" label="插件参数 JSON（可选）">
                      <n-input v-model:value="agentPluginJson" :disabled="isReadOnly" type="textarea" :autosize="{ minRows: 2, maxRows: 6 }" class="kf-mono" size="small" placeholder='{"target": "api"}' @blur="applyPluginJson" />
                    </n-form-item>
                  </template>
                  <n-form-item v-if="selectedStep.kind === 'ui_test'" label="Playwright 脚本">
                    <n-input v-model:value="selectedStep.script" :disabled="isReadOnly" size="small" @focus="lastFocusedField = 'cmd'" />
                  </n-form-item>
                  <n-form-item v-if="selectedStep.kind === 'approval'" label="审批人（留空 = 任意管理员审批）">
                    <n-select
                      v-model:value="selectedStep.approvers"
                      :disabled="isReadOnly"
                      multiple
                      filterable
                      size="small"
                      :options="memberOptions"
                      placeholder="选择团队成员"
                    />
                  </n-form-item>
                  <template v-if="selectedStep.kind === 'upload'">
                    <n-form-item label="目标服务器">
                      <n-select v-model:value="selectedStep.server_id" :disabled="isReadOnly" size="small" filterable :options="uploadServerOptions" placeholder="选择 SFTP/FTP 服务器" />
                    </n-form-item>
                    <n-form-item label="本地文件（支持 glob）">
                      <n-input v-model:value="selectedStep.local" :disabled="isReadOnly" size="small" class="kf-mono" placeholder="dist/*" @focus="lastFocusedField = 'upload_local'" />
                    </n-form-item>
                    <n-form-item label="远端目录（可空）">
                      <n-input v-model:value="selectedStep.remote_dir" :disabled="isReadOnly" size="small" class="kf-mono" placeholder="/var/www/releases" @focus="lastFocusedField = 'upload_remote'" />
                    </n-form-item>
                  </template>

                  <!-- 条件显示、可折叠的变量快捷插入芯片托盘 -->
                  <div v-if="stepSupportsVars || lastFocusedField === 'if'" class="var-tray">
                    <button type="button" class="var-tray-hd" @click="varTrayOpen = !varTrayOpen">
                      <span class="var-tray-title">
                        <ChevronDown v-if="varTrayOpen" :size="13" />
                        <ChevronRight v-else :size="13" />
                        <span>变量快捷插入</span>
                        <span class="var-count kf-num">{{ inputVarChips.length + envAndSecretChips.length + upstreamVarChips.length }}</span>
                      </span>
                      <span class="var-target-tip">目标: {{ lastFocusedField === 'if' ? 'if 条件' : lastFocusedField === 'upload_remote' ? '远端目录' : lastFocusedField === 'upload_local' ? '本地文件' : lastFocusedField.startsWith('plugin_param:') ? '参数 ' + lastFocusedField.slice(13) : '执行内容' }}</span>
                    </button>
                    <div v-if="varTrayOpen" class="var-tray-body">
                      <div class="var-row">
                        <span class="var-grp">入参</span>
                        <button v-for="v in inputVarChips" :key="v" type="button" class="var-chip" :disabled="isReadOnly" @click="insertVarToken(v)">{{ v }}</button>
                      </div>
                      <div v-if="envAndSecretChips.length" class="var-row">
                        <span class="var-grp">环境</span>
                        <button v-for="v in envAndSecretChips" :key="v" type="button" class="var-chip secret" :disabled="isReadOnly" @click="insertVarToken(v)">{{ v }}</button>
                      </div>
                      <div v-if="upstreamVarChips.length" class="var-row">
                        <span class="var-grp">上游</span>
                        <button v-for="v in upstreamVarChips" :key="v" type="button" class="var-chip upstream" :disabled="isReadOnly" @click="insertVarToken(v)">{{ v }}</button>
                      </div>
                    </div>
                  </div>

                  <div class="adv-panel">
                    <button type="button" class="adv-hd" @click="execCtrlOpen = !execCtrlOpen">
                      <span class="adv-hd-title">
                        <ChevronDown v-if="execCtrlOpen" :size="13" />
                        <ChevronRight v-else :size="13" />
                        <span>执行控制</span>
                      </span>
                      <span class="adv-summary kf-num">{{ execCtrlSummary }}</span>
                    </button>
                    <div v-if="execCtrlOpen" class="adv-body">
                      <n-form-item label="条件表达式 if（留空总是执行）">
                        <div style="width:100%">
                          <n-input
                            v-model:value="selectedStep.if_expr"
                            :disabled="isReadOnly"
                            size="small"
                            class="kf-mono"
                            placeholder="params.ENV == 'prod'"
                            @focus="lastFocusedField = 'if'"
                          />
                          <div class="if-presets">
                            <n-button size="tiny" dashed :disabled="isReadOnly" @click="selectedStep.if_expr = `params.ENV == 'prod'`">ENV=prod</n-button>
                            <n-button size="tiny" dashed :disabled="isReadOnly" @click="selectedStep.if_expr = 'success()'">success()</n-button>
                            <n-button size="tiny" dashed :disabled="isReadOnly" @click="selectedStep.if_expr = 'always()'">always()</n-button>
                          </div>
                        </div>
                      </n-form-item>

                      <div class="kf-flex">
                        <n-form-item label="超时(秒)" style="flex:1">
                          <n-input-number v-model:value="selectedStep.timeout_secs" :disabled="isReadOnly" size="small" :min="1" placeholder="600" style="width:100%" />
                        </n-form-item>
                        <n-form-item label="失败重试" style="flex:1">
                          <n-input-number v-model:value="selectedStep.retries" :disabled="isReadOnly" size="small" :min="0" :max="10" style="width:100%" />
                        </n-form-item>
                      </div>

                      <div class="switch-row">
                        <span>失败继续（容错 continue-on-error）</span>
                        <n-switch v-model:value="selectedStep.continue_on_error" :disabled="isReadOnly" size="small" />
                      </div>
                      <div class="switch-row">
                        <span>禁用此步骤（运行时跳过）</span>
                        <n-switch :value="isStepDisabled(selectedStep)" :disabled="isReadOnly" size="small" @update:value="() => selectedStep && toggleStepDisabled(selectedStep)" />
                      </div>
                    </div>
                  </div>

                  <div v-if="!isReadOnly" class="insp-step-actions">
                    <n-button size="small" secondary style="flex:1" @click="duplicateStep(selectedJob, selectedJob.steps.findIndex(x => x.id === selectedStep!.id))">复制步骤</n-button>
                    <n-button size="small" type="error" secondary style="flex:1" @click="deleteStep(selectedJob, selectedJob.steps.findIndex(x => x.id === selectedStep!.id))">删除步骤</n-button>
                  </div>
                </n-form>
              </template>
              <n-empty v-else description="请在左侧泳道点击任意步骤卡片" size="small" style="margin-top:40px" />
            </template>

            <!-- Tab 2: 当前分支 (Job) -->
            <template v-else-if="inspectorTab === 'job'">
              <template v-if="selectedJob">
                <n-form label-placement="top" size="small">
                  <n-form-item label="任务分支名称">
                    <n-input v-model:value="selectedJob.name" :disabled="isReadOnly" size="small" />
                  </n-form-item>
                  <n-form-item label="分支标识 (job key)">
                    <n-input
                      :value="selectedJob.key"
                      :disabled="isReadOnly"
                      size="small"
                      class="kf-mono"
                      @update:value="(v: string) => { const old = selectedJob!.key; selectedJob!.key = v; onJobKeyBlur(selectedJob!, old) }"
                    />
                  </n-form-item>
                  <n-form-item label="执行位置">
                    <n-select
                      :value="selectedJob.target"
                      :disabled="isReadOnly"
                      size="small"
                      :options="[
                        { label: '本机执行 (local)', value: 'local' },
                        { label: 'Docker 容器隔离 (docker)', value: 'docker' },
                        { label: 'SSH 远程服务器 (ssh)', value: 'ssh' },
                        { label: '探针节点 (agent)', value: 'agent' },
                      ]"
                      @update:value="(v: string) => onJobTargetChange(selectedJob!, v)"
                    />
                  </n-form-item>
                  <n-form-item v-if="selectedJob.target === 'ssh'" label="目标 SSH 服务器">
                    <n-select v-model:value="selectedJob.target_server" :disabled="isReadOnly" size="small" filterable :options="sshServerOptions" placeholder="选择 SSH 服务器" />
                  </n-form-item>
                  <template v-if="selectedJob.target === 'agent'">
                    <n-form-item label="探针调度方式">
                      <n-radio-group :value="agentSelectMode" :disabled="isReadOnly" size="small" @update:value="setAgentSelectMode">
                        <n-radio-button value="id">指定探针</n-radio-button>
                        <n-radio-button value="label">按标签调度</n-radio-button>
                      </n-radio-group>
                    </n-form-item>
                    <n-form-item v-if="agentSelectMode === 'id'" label="目标探针">
                      <n-select v-model:value="selectedJob.target_server" :disabled="isReadOnly" size="small" filterable :options="agentOptions" placeholder="选择探针节点（到「服务器与探针」接入）" />
                    </n-form-item>
                    <n-form-item v-else label="匹配标签（逗号分隔）">
                      <div style="width:100%">
                        <n-input v-model:value="agentLabelText" :disabled="isReadOnly" size="small" class="kf-mono" placeholder="如：windows, vs2022" />
                        <div v-if="allAgentLabels.length" class="kf-flex" style="flex-wrap:wrap;gap:4px;margin-top:6px">
                          <button v-for="lb in allAgentLabels" :key="lb" type="button" class="var-chip" :disabled="isReadOnly" @click="appendAgentLabel(lb)">+ {{ lb }}</button>
                        </div>
                      </div>
                    </n-form-item>
                    <n-alert v-if="selectedAgentIsPluginOnly && jobHasShellStep" type="warning" size="small" style="margin-bottom:10px">
                      该探针处于「仅插件白名单」模式，禁止执行 Shell/部署脚本步骤，请改用「探针插件 / 预授权动作」节点。
                    </n-alert>
                  </template>
                  <n-form-item label="拉取代码（needCode）">
                    <n-select
                      :value="selectedJob.checkout === true ? 'always' : selectedJob.checkout === false ? 'never' : 'auto'"
                      :disabled="isReadOnly"
                      size="small"
                      :options="[
                        { label: '自动（按步骤类型判断）', value: 'auto' },
                        { label: '总是拉取代码', value: 'always' },
                        { label: '不拉取代码', value: 'never' },
                      ]"
                      @update:value="(v: string) => (selectedJob!.checkout = v === 'always' ? true : v === 'never' ? false : undefined)"
                    />
                  </n-form-item>
                  <n-form-item
                    v-if="selectedJob.checkout !== false && (selectedJob.target === 'agent' || selectedJob.target === 'ssh')"
                    label="源码拉取方式"
                  >
                    <div style="width:100%">
                      <n-select
                        :value="selectedJob.checkout_mode || 'inherit'"
                        :disabled="isReadOnly"
                        size="small"
                        :options="[
                          { label: `继承项目默认（${projectCheckoutMode === 'node' ? '节点层自拉' : '服务端拉取下发'}）`, value: 'inherit' },
                          { label: '主服务端拉取并下发 (server)', value: 'server' },
                          { label: '节点层自行拉取 (node)', value: 'node' },
                        ]"
                        @update:value="(v: string) => (selectedJob!.checkout_mode = v === 'server' || v === 'node' ? v : undefined)"
                      />
                      <n-alert
                        v-if="selectedJob.target === 'agent' && selectedAgentIsPluginOnly && effectiveJobCheckoutMode === 'node'"
                        type="warning"
                        size="small"
                        style="margin-top:8px"
                      >
                        该探针处于「仅插件白名单」模式，建议使用「主服务端拉取并下发」，避免向探针下发 Git 凭据。
                      </n-alert>
                    </div>
                  </n-form-item>

                  <div class="sec-title">工具链版本 <span class="kf-muted">留空继承工作流全局</span></div>
                  <div class="tc-grid" style="margin-bottom:12px">
                    <div class="tc-item"><label>JDK</label><n-select :value="getJobTc('jdk')" :disabled="isReadOnly" size="small" clearable filterable tag :placeholder="form.jdk ? `继承 ${form.jdk}` : '默认'" :options="tcOpts('java', ['8', '11', '17', '21'])" @update:value="(v: string | null) => setJobTc('jdk', v)" /></div>
                    <div class="tc-item"><label>Maven</label><n-select :value="getJobTc('maven')" :disabled="isReadOnly" size="small" clearable filterable tag :placeholder="form.maven ? `继承 ${form.maven}` : '默认'" :options="tcOpts('maven', ['3.9', '3.8'])" @update:value="(v: string | null) => setJobTc('maven', v)" /></div>
                    <div class="tc-item"><label>Node.js</label><n-select :value="getJobTc('node')" :disabled="isReadOnly" size="small" clearable filterable tag :placeholder="form.node ? `继承 ${form.node}` : '默认'" :options="tcOpts('node', ['20', '22', '24', '26'])" @update:value="(v: string | null) => setJobTc('node', v)" /></div>
                    <div class="tc-item"><label>Rust</label><n-select :value="getJobTc('rust')" :disabled="isReadOnly" size="small" clearable filterable tag :placeholder="form.rust ? `继承 ${form.rust}` : '默认'" :options="tcOpts('rust', ['stable', '1.85'])" @update:value="(v: string | null) => setJobTc('rust', v)" /></div>
                    <div class="tc-item"><label>Go</label><n-select :value="getJobTc('go')" :disabled="isReadOnly" size="small" clearable filterable tag :placeholder="form.go ? `继承 ${form.go}` : '默认'" :options="tcOpts('go', ['1.24', '1.23', '1.22'])" @update:value="(v: string | null) => setJobTc('go', v)" /></div>
                    <div v-for="ct in customTypes" :key="ct.id" class="tc-item">
                      <label>{{ ct.label }}</label>
                      <n-select :value="getJobTc(ct.key)" :disabled="isReadOnly" size="small" clearable filterable tag :placeholder="form.customTc[ct.key] ? `继承 ${form.customTc[ct.key]}` : `${ct.key} 版本`" :options="tcOpts(ct.key, [])" @update:value="(v: string | null) => setJobTc(ct.key, v)" />
                    </div>
                  </div>

                  <div class="sec-title">上游依赖（needs · 自动触发分列与 SVG 连线）</div>
                  <div v-if="jobs.length > 1" class="needs-list">
                    <label
                      v-for="other in jobs.filter(o => o.id !== selectedJob!.id)"
                      :key="other.id"
                      class="needs-item"
                    >
                      <n-checkbox
                        :checked="(selectedJob.needs || []).includes(other.key)"
                        :disabled="isReadOnly"
                        @update:checked="(chk: boolean) => toggleJobNeed(selectedJob!, other.key, chk)"
                      />
                      <span class="needs-item-name">{{ other.name }}</span>
                      <span class="needs-item-key kf-mono">{{ other.key }}</span>
                    </label>
                  </div>
                  <div v-else class="kf-muted" style="font-size:12px">当前仅有一个分支；点击左侧「+ 新建任务分支」可配置并行拓扑。</div>

                  <n-button v-if="jobs.length > 1 && !isReadOnly" block size="small" type="error" secondary style="margin-top:16px" @click="deleteJobBranch(selectedJob)">
                    删除当前分支
                  </n-button>
                </n-form>
              </template>
            </template>

            <!-- Tab 1: 工作流全局 -->
            <template v-else>
              <n-form label-placement="top" size="small">
                <n-form-item label="所属项目">
                  <div><b>{{ projectName }}</b></div>
                </n-form-item>
                <n-form-item label="触发方式">
                  <n-select
                    v-model:value="form.trigger"
                    size="small"
                    :options="[
                      { label: '手动触发 (manual)', value: 'manual' },
                      { label: 'Cron 定时 (cron)', value: 'cron' },
                      { label: 'Git Webhook (webhook)', value: 'webhook' },
                      { label: '手动 + Webhook (both)', value: 'both' },
                    ]"
                  />
                </n-form-item>
                <n-form-item v-if="form.trigger === 'webhook' || form.trigger === 'both'" label="Webhook 触发分支 / Tag 过滤">
                  <n-input v-model:value="form.webhook_branches" size="small" class="kf-mono" placeholder="留空不限；如 main, release/*, tag:v*, !wip/*" />
                </n-form-item>
                <n-form-item label="并发控制策略">
                  <n-select
                    v-model:value="form.concurrency_mode"
                    size="small"
                    :options="[
                      { label: '允许并发执行 (allow)', value: 'allow' },
                      { label: '取消同分支/组旧运行 (cancel_previous)', value: 'cancel_previous' },
                      { label: '同分支/组互斥排队 (queue_exclusive)', value: 'queue_exclusive' },
                    ]"
                  />
                </n-form-item>
                <n-form-item v-if="form.concurrency_mode !== 'allow'" label="自定义并发分组（可选，支持 ${branch}）">
                  <n-input v-model:value="form.concurrency_group" size="small" class="kf-mono" placeholder="留空按 工作流+分支 隔离，如 deploy-${branch}" />
                </n-form-item>
                <div class="switch-row" style="margin-bottom:12px">
                  <span>启用该工作流</span>
                  <n-switch v-model:value="form.enabled" size="small" />
                </div>
                <n-form-item label="仓库 YAML 路径（留空为平台托管）">
                  <n-input v-model:value="form.repo_workflow_path" size="small" class="kf-mono" placeholder=".kunai-flow/release.yml" />
                </n-form-item>

                <div class="sec-title">工具链版本 <span class="kf-muted">留空不校验</span></div>
                <div class="tc-grid">
                  <div class="tc-item"><label>JDK</label><n-select v-model:value="form.jdk" size="small" clearable :placeholder="tcPlaceholder('JAVA_VER')" :options="tcOpts('java', ['8', '11', '17', '21'])" /></div>
                  <div class="tc-item"><label>Maven</label><n-select v-model:value="form.maven" size="small" clearable :placeholder="tcPlaceholder('MVN_VER')" :options="tcOpts('maven', ['3.9', '3.8'])" /></div>
                  <div class="tc-item"><label>Node.js</label><n-select v-model:value="form.node" size="small" clearable :placeholder="tcPlaceholder('NODE_VER')" :options="tcOpts('node', ['20', '22', '24'])" /></div>
                  <div class="tc-item"><label>Rust</label><n-select v-model:value="form.rust" size="small" clearable filterable tag :placeholder="tcPlaceholder('RUST_VER')" :options="tcOpts('rust', ['stable', '1.85'])" /></div>
                  <div class="tc-item"><label>Go</label><n-select v-model:value="form.go" size="small" clearable filterable tag :placeholder="tcPlaceholder('GO_VER')" :options="tcOpts('go', ['1.24', '1.23', '1.22'])" /></div>
                  <div v-for="ct in customTypes" :key="ct.id" class="tc-item">
                    <label>{{ ct.label }}</label>
                    <n-select v-model:value="form.customTc[ct.key]" size="small" clearable filterable tag :placeholder="`${ct.key} 版本`" :options="tcOpts(ct.key, [])" />
                  </div>
                </div>

                <div class="sec-title">环境变量</div>
                <div v-if="!form.envRows.length" class="kf-muted" style="font-size:11px;margin-bottom:6px">暂无环境变量</div>
                <div v-for="(r, i) in form.envRows" :key="i" class="env-row">
                  <n-input v-model:value="r.key" size="tiny" placeholder="KEY" />
                  <n-select v-model:value="r.source" size="tiny" :options="[{ label: '明文', value: 'plain' }, { label: '凭据', value: 'cred' }]" />
                  <n-input v-if="r.source === 'plain'" v-model:value="r.value" size="tiny" placeholder="值" />
                  <n-select v-else v-model:value="r.value" size="tiny" :options="credOptions" placeholder="选择凭据" />
                  <n-button size="tiny" text type="error" @click="form.envRows.splice(i, 1)">×</n-button>
                </div>
                <n-button size="tiny" dashed block @click="form.envRows.push({ key: '', source: 'plain', value: '' })">+ 添加环境变量</n-button>

                <div class="sec-title">触发参数 <span class="kf-muted">手动触发弹窗按此渲染表单</span></div>
                <div v-if="!form.inputs.length" class="kf-muted" style="font-size:11px;margin-bottom:6px">
                  暂无触发参数：手动触发弹窗仅提供「附加参数」。声明后可在步骤命令中用 {{ inputsExprHint }} 引用（if 条件同样支持 {{ inputsCondHint }}）
                </div>
                <div v-for="(inp, i) in form.inputs" :key="i" class="ti-card">
                  <div class="ti-row">
                    <n-input v-model:value="inp.key" size="tiny" class="kf-mono" placeholder="KEY（如 ENV）" />
                    <n-input v-model:value="inp.label" size="tiny" placeholder="显示名称（如 部署环境）" />
                    <n-button size="tiny" text type="error" @click="form.inputs.splice(i, 1)">×</n-button>
                  </div>
                  <div class="ti-row">
                    <n-select v-model:value="inp.type" size="tiny" :options="inputTypeOptions" />
                    <n-select v-if="inp.type === 'choice'" v-model:value="inp.widget" size="tiny" :options="[{ label: '下拉选择', value: 'select' }, { label: '单选按钮', value: 'radio' }]" />
                    <n-checkbox v-model:checked="inp.required" size="small">必填</n-checkbox>
                  </div>
                  <n-input
                    v-if="inp.type === 'choice'"
                    v-model:value="inp.optionsText"
                    type="textarea"
                    size="tiny"
                    :autosize="{ minRows: 2, maxRows: 5 }"
                    placeholder="选项，每行一个（如 test / prod）"
                    class="kf-mono"
                  />
                  <div class="ti-row">
                    <n-select v-if="inp.type === 'choice'" v-model:value="inp.default" size="tiny" clearable placeholder="默认值（可不填）" :options="inputChoiceOptions(inp)" />
                    <n-select v-else-if="inp.type === 'boolean'" v-model:value="inp.default" size="tiny" :options="[{ label: '默认 false', value: 'false' }, { label: '默认 true', value: 'true' }]" />
                    <n-input v-else v-model:value="inp.default" size="tiny" placeholder="默认值（可不填）" />
                  </div>
                  <n-input v-model:value="inp.help" size="tiny" placeholder="字段说明 / 提示（可选）" />
                </div>
                <n-button size="tiny" dashed block @click="addTriggerInput">+ 添加触发参数</n-button>

                <div class="sec-title">制品归档路径</div>
                <div class="kf-flex" style="margin-bottom:6px">
                  <n-input v-model:value="newArtifact" size="tiny" class="kf-mono" placeholder="如 dist/*.tar.gz" @keyup.enter="addArtifact" />
                  <n-button size="tiny" @click="addArtifact">添加</n-button>
                </div>
                <div class="kf-flex" style="flex-wrap:wrap">
                  <n-tag v-for="(a, i) in form.artifacts" :key="a" size="small" closable @close="form.artifacts.splice(i, 1)">{{ a }}</n-tag>
                </div>
              </n-form>
            </template>
          </div>
        </aside>
      </template>

      <!-- YAML 源码模式 -->
      <template v-else>
        <div class="yaml-pane">
          <div class="yaml-bar">
            <span class="kf-mono">workflow.yml（与泳道画布双向同步）</span>
            <div class="kf-flex">
              <n-button size="tiny" @click="refreshYaml(true)">从画布重新生成</n-button>
              <n-button size="tiny" type="primary" @click="applyYaml(true)">应用 YAML 并切回画布</n-button>
            </div>
          </div>
          <div v-if="yamlErrorList.length" class="yaml-errs">
            <div v-for="(err, i) in yamlErrorList" :key="i" class="yaml-err-item" @click="gotoYamlError(err)">⚠ {{ err }}</div>
          </div>
          <div ref="yamlContainer" class="yaml-host"></div>
        </div>
      </template>

      <!-- 右栏常驻 AI 助手停靠面板（画布/YAML 双模式切换不断流） -->
      <aside
        v-show="!inspectorCollapsed && rightPaneMode === 'ai'"
        class="ai-dock-pane"
        :style="{ width: aiPaneWidth + 'px' }"
      >
        <div class="ai-resize-handle" title="拖拽调整宽度" @mousedown="startAiResize"></div>
        <FlowAiAssistant
          :pipeline-id="editId"
          :project-id="form.project_id"
          :project-name="projectName"
          :workflow-name="form.name"
          :is-read-only="isReadOnly"
          :visible="!inspectorCollapsed && rightPaneMode === 'ai'"
          :get-live-yaml="getLiveWorkflowYaml"
          @close="closeAiAssistant"
          @apply-yaml="onApplyAiYaml"
          @undo="undoCanvas"
          @save-and-run="saveAndOpenRun"
        />
      </aside>
    </div>

    <!-- 浮动 9 类节点快速插入浮层 -->
    <Teleport to="body">
      <div v-if="picker.open" class="picker-backdrop" @click="closeInsertPicker">
        <div
          class="picker-box"
          :style="{ left: `${picker.left}px`, top: `${picker.top}px` }"
          @click.stop
        >
          <div class="picker-hd">
            <span>插入步骤到「{{ pickerJobName }}」#{{ picker.insertIndex + 1 }}</span>
            <button type="button" class="picker-close" @click="closeInsertPicker">✕</button>
          </div>
          <div class="picker-search-wrap">
            <n-input v-model:value="picker.query" size="small" autofocus clearable placeholder="搜索 9 类节点（如 审批 / UI / 上传）..." />
          </div>
          <div class="picker-list">
            <template v-if="filteredPickerGroups.length">
              <div v-for="g in filteredPickerGroups" :key="g.group" class="picker-grp">
                <div class="picker-grp-hd">{{ g.group }}</div>
                <button
                  v-for="item in g.items"
                  :key="item.kind"
                  type="button"
                  class="picker-item"
                  :style="{ '--node-accent': item.color }"
                  @click="pickInsertKind(item.kind)"
                >
                  <span class="palette-dot" :style="{ background: item.color }"></span>
                  <span class="picker-item-label">{{ item.label }}</span>
                  <span class="picker-item-kind kf-mono">{{ item.kind }}</span>
                </button>
              </div>
            </template>
            <div v-else class="picker-empty">没有匹配的节点类型</div>
          </div>
        </div>
      </div>
    </Teleport>

    <!-- Dry Run 预检抽屉 -->
    <n-drawer v-model:show="dryRunOpen" :width="480">
      <n-drawer-content title="Dry Run 预检报告" closable>
        <n-spin :show="dryRunning">
          <template v-if="dryResult">
            <n-alert :type="dryResult.ok ? 'success' : 'error'" :title="dryResult.ok ? '预检通过，可以执行' : '发现配置问题'" style="margin-bottom:12px" />
            <div v-if="dryResult.errors?.length" style="margin-bottom:12px">
              <div class="sec-title">错误</div>
              <div v-for="(e, i) in dryResult.errors" :key="i" style="color:var(--kf-danger-ink);font-size:12px;margin-bottom:4px">• {{ e }}</div>
            </div>
            <div v-if="dryResult.warnings?.length" style="margin-bottom:12px">
              <div class="sec-title">警告</div>
              <div v-for="(w, i) in dryResult.warnings" :key="i" style="color:var(--kf-warn-ink);font-size:12px;margin-bottom:4px">• {{ w }}</div>
            </div>
            <div v-if="dryResult.job_stages?.length && dryResult.jobs_count > 1" style="margin-bottom:12px">
              <div class="sec-title">分支执行分层（needs）</div>
              <div v-for="(lv, i) in dryResult.job_stages" :key="'js-' + i" style="font-size:12px;margin-bottom:4px">
                Stage {{ i + 1 }}：{{ Array.isArray(lv) ? lv.join(' / ') : lv }}
              </div>
            </div>
            <div v-if="dryResult.levels?.length" style="margin-bottom:12px">
              <div class="sec-title">{{ dryResult.jobs_count > 1 ? '首分支步骤拓扑分层' : '拓扑执行分层' }}</div>
              <div v-for="(lv, i) in dryResult.levels" :key="i" style="font-size:12px;margin-bottom:4px">
                Stage {{ i + 1 }}：{{ Array.isArray(lv) ? lv.join(' / ') : lv }}
              </div>
            </div>
            <div v-if="dryResult.toolchain_report?.length">
              <div class="sec-title">工具链预检</div>
              <div v-for="(tc, i) in dryResult.toolchain_report" :key="'tc-' + i" style="font-size:12px;margin-bottom:4px;display:flex;align-items:center;gap:6px;flex-wrap:wrap">
                <n-tag size="tiny" :bordered="false" :type="tc.ok ? 'success' : 'error'">{{ tc.ok ? '通过' : '缺失' }}</n-tag>
                <span v-if="tc.job" class="kf-muted">[{{ tc.job }}]</span>
                <b>{{ tc.tool }}</b>
                <span class="kf-mono kf-muted">要求 {{ tc.want }} · 实际 {{ tc.got }}</span>
                <span v-if="tc.target" class="kf-muted" style="font-size:11px">({{ tc.target }})</span>
              </div>
            </div>
          </template>
        </n-spin>
      </n-drawer-content>
    </n-drawer>

    <!-- 仓库 YAML 扫描弹窗 -->
    <n-modal v-model:show="showRepoModal" preset="card" title="仓库 YAML 驱动" style="width: 640px; max-width: 94vw">
      <div class="kf-flex" style="margin-bottom:12px">
        <n-select v-model:value="form.default_branch" size="small" :options="branchOptions" placeholder="分支" style="width:200px" />
        <n-button size="small" :loading="repoScanning" @click="scanRepoFiles">重新扫描仓库</n-button>
      </div>
      <n-spin :show="repoScanning">
        <div v-if="repoFiles.length" class="repo-file-list">
          <div v-for="f in repoFiles" :key="f.path" class="repo-file-item">
            <span class="kf-mono">{{ f.path }}</span>
            <div class="kf-flex">
              <n-button size="tiny" secondary @click="importRepoFileToCanvas(f)">导入到画布</n-button>
              <n-button size="tiny" type="primary" @click="bindRepoFileToCanvas(f)">绑定为驱动文件</n-button>
            </div>
          </div>
        </div>
        <div v-else-if="repoScanning" class="repo-scanning-box">正在扫描仓库工作流文件…</div>
        <n-empty v-else description="当前分支未扫描到 .kunai-flow/*.yml 工作流文件" size="small" />
      </n-spin>
    </n-modal>

    <!-- 统一手动试跑弹窗 -->
    <RunWorkflowModal
      v-model:show="showRun"
      :pipeline-id="editId || undefined"
      :pipeline-name="form.name"
      :project-id="form.project_id"
      :default-branch="form.default_branch"
      @triggered="(r: any) => r.run_id ? router.push('/runs/' + r.run_id) : router.push('/builds?id=' + r.build_id)"
    />

    <!-- 画布自定义右键菜单 -->
    <KfContextMenu :show="ctx.show" :x="ctx.x" :y="ctx.y" :items="ctx.items" @select="onCtxSelect" />
  </div>
</template>

<style scoped>
.studio { display: flex; flex-direction: column; width: 100%; height: 100vh; background: var(--kf-bg); color: var(--kf-ink); overflow: hidden; }
.studio-bar { display: flex; align-items: center; gap: 8px; flex-wrap: nowrap; padding: 7px 12px; background: var(--kf-surface); border-bottom: 1px solid var(--kf-border); flex-shrink: 0; overflow-x: auto; }
.wf-title-input { width: 184px; flex-shrink: 0; }
.spacer { flex: 1; min-width: 8px; }
.tb-group { display: inline-flex; align-items: center; gap: 2px; }
.tb-icon-btn {
  width: 28px;
  height: 28px;
  border-radius: var(--kf-radius-sm);
  border: 1px solid transparent;
  background: transparent;
  color: var(--kf-muted);
  display: inline-flex;
  align-items: center;
  justify-content: center;
  cursor: pointer;
  flex-shrink: 0;
  transition: background-color 0.14s, color 0.14s, border-color 0.14s;
}
.tb-icon-btn:hover:not(:disabled) { background: var(--kf-surface-soft); color: var(--kf-ink); border-color: var(--kf-border); }
.tb-icon-btn:disabled { opacity: 0.35; cursor: not-allowed; }

.repo-banner { display: flex; align-items: center; justify-content: space-between; gap: 10px; flex-wrap: wrap; padding: 7px 14px; background: var(--kf-warn-bg); border-bottom: 1px solid var(--kf-warn-border); color: var(--kf-warn-ink); font-size: 12px; flex-shrink: 0; }
.repo-banner-text { display: flex; align-items: center; gap: 8px; flex-wrap: wrap; }

.studio-body { flex: 1; display: flex; min-height: 0; overflow: hidden; }

/* 左栏：精致节点库 */
.palette-pane { width: 196px; background: var(--kf-surface); border-right: 1px solid var(--kf-border); display: flex; flex-direction: column; flex-shrink: 0; transition: width 0.18s; }
.palette-pane.collapsed { width: 44px; }
.palette-hd { display: flex; align-items: center; justify-content: space-between; padding: 8px 9px; border-bottom: 1px solid var(--kf-border); }
.palette-title { font-size: 12px; font-weight: 600; color: var(--kf-ink); padding-left: 2px; }
.palette-scroll { flex: 1; overflow-y: auto; padding: 10px 9px; display: flex; flex-direction: column; gap: 12px; }
.palette-scroll::-webkit-scrollbar,
.canvas-pane::-webkit-scrollbar,
.insp-scroll::-webkit-scrollbar { width: 4px; height: 4px; }
.palette-scroll::-webkit-scrollbar-thumb,
.canvas-pane::-webkit-scrollbar-thumb,
.insp-scroll::-webkit-scrollbar-thumb { background: transparent; border-radius: 99px; }
.palette-scroll:hover::-webkit-scrollbar-thumb,
.canvas-pane:hover::-webkit-scrollbar-thumb,
.insp-scroll:hover::-webkit-scrollbar-thumb { background: color-mix(in srgb, var(--kf-muted) 30%, transparent); }
.palette-scroll::-webkit-scrollbar-thumb:hover,
.canvas-pane::-webkit-scrollbar-thumb:hover,
.insp-scroll::-webkit-scrollbar-thumb:hover { background: color-mix(in srgb, var(--kf-muted) 52%, transparent); }
.palette-grp-label { font-size: 11px; font-weight: 600; color: var(--kf-muted); margin-bottom: 5px; padding-left: 2px; }
.palette-list { display: flex; flex-direction: column; gap: 5px; }
.palette-item {
  display: flex;
  align-items: center;
  gap: 8px;
  padding: 6px 9px;
  border-radius: var(--kf-radius-sm);
  border: 1px solid var(--kf-border);
  border-left: 3px solid var(--node-accent, var(--kf-primary));
  background: var(--kf-surface);
  color: var(--kf-ink);
  font-size: 12px;
  font-weight: 500;
  cursor: grab;
  user-select: none;
  transition: background-color 0.12s, border-color 0.12s, transform 0.12s;
}
.palette-item:hover {
  background: color-mix(in srgb, var(--node-accent, var(--kf-primary)) 8%, var(--kf-surface));
  border-color: color-mix(in srgb, var(--node-accent, var(--kf-primary)) 35%, var(--kf-border));
  border-left-color: var(--node-accent, var(--kf-primary));
  transform: translateY(-1px);
}
.palette-item.disabled { opacity: 0.45; pointer-events: none; }
.palette-dot { width: 7px; height: 7px; border-radius: 50%; flex-shrink: 0; }
.palette-item-label { flex: 1; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
.palette-plus { color: var(--kf-muted); opacity: 0.55; flex-shrink: 0; }
.palette-foot { padding: 9px; border-top: 1px solid var(--kf-border); }

/* 中栏：并行 DAG 泳道画布 */
.canvas-shell { flex: 1; position: relative; min-width: 0; overflow: hidden; display: flex; }
.canvas-pane {
  flex: 1;
  overflow: auto;
  padding: 20px 24px 68px;
  background-color: var(--kf-bg);
  background-image: radial-gradient(var(--kf-canvas-dot) 1px, transparent 1px);
  background-size: 20px 20px;
  position: relative;
}
.canvas-pane.space-pan { cursor: grab; user-select: none; }
.canvas-pane.panning { cursor: grabbing; user-select: none; }
.canvas-alerts { display: flex; flex-wrap: wrap; gap: 8px; margin-bottom: 12px; }
.canvas-ai-cta {
  display: inline-flex; align-items: center; gap: 8px; margin-bottom: 12px;
  padding: 6px 8px 6px 12px; border-radius: 99px;
  background: var(--kf-surface); border: 1px solid var(--kf-primary-border);
  color: var(--kf-ink-2); font-size: 12px; box-shadow: var(--kf-shadow-sm);
}
.canvas-ai-cta-ico { color: var(--kf-primary); flex-shrink: 0; }
.canvas-ai-cta-btn {
  border: none; border-radius: 99px; padding: 3px 10px;
  background: var(--kf-primary); color: var(--kf-on-primary);
  font-size: 11.5px; font-weight: 600; cursor: pointer;
}
.canvas-ai-cta-btn:hover { background: var(--kf-primary-hover); }
.cycle-pill { display: inline-flex; align-items: center; gap: 6px; padding: 6px 12px; border-radius: var(--kf-radius-sm); background: var(--kf-danger-bg); border: 1px solid var(--kf-danger-border); color: var(--kf-danger-ink); font-size: 11.5px; font-weight: 600; }

.dag-scale-box { position: relative; }
.dag-stage-wrap { position: relative; width: max-content; padding: 8px 20px 36px 4px; }
.dag-svg { position: absolute; inset: 0; pointer-events: none; overflow: visible; z-index: 1; }
.dag-edge-active { stroke-dasharray: 6 4; animation: dagFlow 1.2s linear infinite; }
@keyframes dagFlow { to { stroke-dashoffset: -20; } }

.dag-row { position: relative; z-index: 2; display: flex; align-items: flex-start; gap: 46px; }

.terminal-node { margin-top: 74px; position: relative; padding: 7px 14px; border-radius: var(--kf-radius); font-size: 12px; font-weight: 600; display: inline-flex; align-items: center; gap: 8px; flex-shrink: 0; cursor: grab; user-select: none; }
.terminal-node.is-dragging { cursor: grabbing; z-index: 25; box-shadow: var(--kf-shadow-modal); transition: none !important; }
.start-node { background: var(--kf-sider-logo-bg); color: var(--kf-sider-logo-ink); }
.end-node { background: var(--kf-surface); color: var(--kf-ink-2); border: 1px solid var(--kf-border-strong); }

.dag-port { width: 8px; height: 8px; border-radius: 50%; background: var(--kf-surface); border: 1.5px solid var(--kf-border-strong); position: absolute; z-index: 3; transition: all 0.14s ease; }
.dag-port.active, .job-lane:hover .dag-port { width: 10px; height: 10px; border-color: var(--kf-primary); background: var(--kf-primary-soft); }
.port-right { right: -5px; top: 50%; transform: translateY(-50%); }
.port-left { left: -5px; top: 50%; transform: translateY(-50%); }
.lane-port-in { left: -5px; top: 24px; }
.lane-port-out { right: -5px; top: 24px; }

.stage-col { display: flex; flex-direction: column; gap: 16px; flex-shrink: 0; }
.stage-col-hd { display: flex; align-items: center; justify-content: space-between; gap: 8px; padding: 0 2px; }
.stage-badge { font-size: 11px; font-weight: 600; padding: 2px 9px; border-radius: 999px; background: var(--kf-surface); color: var(--kf-ink-2); border: 1px solid var(--kf-border); }
.stage-badge.parallel { background: var(--kf-purple-bg); color: var(--kf-purple-ink); border-color: var(--kf-purple-border); }
.stage-add-btn { border: none; background: transparent; color: var(--kf-muted); font-size: 11px; font-weight: 500; cursor: pointer; padding: 2px 6px; border-radius: 6px; transition: color 0.12s, background-color 0.12s; }
.stage-add-btn:hover { color: var(--kf-primary); background: var(--kf-primary-soft); }

/* Job 泳道容器（Figma Frame 风格：柔和灰底 + 细实线，仅拖拽时变虚线） */
.job-lane { position: relative; width: 266px; border-radius: var(--kf-radius); border: 1px solid var(--kf-border); background: var(--kf-surface-soft); box-shadow: var(--kf-shadow-sm); transition: border-color 0.15s, box-shadow 0.15s; }
.job-lane.selected { border-color: var(--kf-primary-border); }
.job-lane.ring { border-color: var(--kf-primary); box-shadow: 0 0 0 3px var(--kf-primary-soft); }
.job-lane.drag-over { border-style: dashed; border-color: var(--kf-primary); background: var(--kf-primary-soft); }
.job-lane.is-dragging { z-index: 25; box-shadow: var(--kf-shadow-modal); transition: none !important; }

.job-lane-hd { display: flex; align-items: flex-start; justify-content: space-between; gap: 6px; padding: 9px 11px 8px; border-bottom: 1px solid var(--kf-border); background: transparent; border-radius: calc(var(--kf-radius) - 1px) calc(var(--kf-radius) - 1px) 0 0; cursor: grab; user-select: none; }
.job-lane.is-dragging .job-lane-hd { cursor: grabbing; }
.lane-grip { color: var(--kf-muted); opacity: 0.5; flex-shrink: 0; margin-top: 2px; transition: opacity 0.12s, color 0.12s; }
.job-lane-hd:hover .lane-grip { opacity: 1; color: var(--kf-ink-2); }
.job-lane-meta { min-width: 0; flex: 1; }
.job-lane-title-row { display: flex; align-items: center; gap: 6px; }
.job-lane-name { font-size: 13px; color: var(--kf-ink); overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
.job-target-pill { font-size: 10.5px; padding: 0 5px; border-radius: 4px; background: var(--kf-surface); border: 1px solid var(--kf-border); color: var(--kf-muted); font-family: 'JetBrains Mono', Menlo, monospace; }
.job-lane-sub { display: flex; flex-wrap: wrap; gap: 6px; margin-top: 3px; font-size: 10.5px; color: var(--kf-muted); }
.needs-pill { background: var(--kf-primary-soft); color: var(--kf-primary); border: 1px solid var(--kf-primary-border); padding: 0 5px; border-radius: 4px; }
.job-meta-pill { background: var(--kf-surface); color: var(--kf-ink-2); border: 1px solid var(--kf-border); padding: 0 5px; border-radius: 4px; }
.lane-del-btn { border: none; background: transparent; color: var(--kf-muted); cursor: pointer; font-size: 15px; line-height: 1; padding: 2px 4px; border-radius: 4px; opacity: 0.45; transition: opacity 0.12s, color 0.12s; }
.job-lane:hover .lane-del-btn { opacity: 1; }
.lane-del-btn:hover { color: var(--kf-danger-ink); background: var(--kf-danger-bg); }

.job-lane-body { padding: 9px; display: flex; flex-direction: column; align-items: stretch; }

/* 时间线：左侧编号圆点 + 贯穿竖线，右侧步骤卡片 */
.step-row { position: relative; display: flex; align-items: flex-start; gap: 8px; }
.step-row::before {
  content: '';
  position: absolute;
  left: 10px;
  top: 0;
  bottom: 0;
  width: 1.5px;
  background: var(--kf-border-strong);
}
.step-row.first::before { top: 14px; }
.step-row.last::before { bottom: calc(100% - 14px); }
.step-row.first.last::before { display: none; }
.step-rail-dot {
  position: relative;
  z-index: 1;
  flex-shrink: 0;
  width: 22px;
  height: 22px;
  margin-top: 3px;
  border-radius: 50%;
  display: inline-flex;
  align-items: center;
  justify-content: center;
  font-size: 11px;
  font-weight: 700;
  cursor: pointer;
  color: var(--node-accent, var(--kf-primary));
  background: color-mix(in srgb, var(--node-accent, var(--kf-primary)) 13%, var(--kf-surface));
  border: 1.5px solid var(--node-accent, var(--kf-primary));
  transition: background-color 0.14s, color 0.14s, box-shadow 0.14s;
}
.step-row:hover .step-rail-dot { box-shadow: 0 0 0 3px color-mix(in srgb, var(--node-accent, var(--kf-primary)) 16%, transparent); }
.step-rail-dot.selected { color: #fff; background: var(--node-accent, var(--kf-primary)); box-shadow: 0 0 0 3px color-mix(in srgb, var(--node-accent, var(--kf-primary)) 22%, transparent); }
.step-rail-dot.disabled { color: var(--kf-muted); background: var(--kf-surface-soft); border: 1.5px dashed var(--kf-border-strong); }
.step-row .step-card { flex: 1; min-width: 0; width: auto; }

.step-edge { height: 18px; width: 100%; display: flex; align-items: center; position: relative; }
.step-edge-line { position: absolute; left: 10px; top: 0; bottom: 0; width: 1.5px; background: var(--kf-border-strong); }
.step-edge-line.off { background: repeating-linear-gradient(to bottom, var(--kf-border-strong) 0 3px, transparent 3px 6px); }
.edge-insert-btn { position: absolute; left: calc(15px + 50% - 9px); width: 18px; height: 18px; border-radius: 50%; border: none; background: var(--kf-primary); color: var(--kf-on-primary); font-size: 12px; font-weight: 700; line-height: 1; cursor: pointer; display: flex; align-items: center; justify-content: center; opacity: 0; transition: opacity 0.14s, transform 0.14s; }
.step-edge:hover .edge-insert-btn, .edge-insert-btn:focus { opacity: 1; transform: scale(1.1); }

/* 步骤卡片（白/深浮层压在柔和泳道底上） */
.step-card { width: 100%; border-radius: var(--kf-radius-sm); border: 1px solid var(--kf-border); background: var(--kf-surface); overflow: hidden; cursor: pointer; transition: border-color 0.14s, box-shadow 0.14s; }
.step-card:hover { border-color: var(--kf-primary-border); }
.step-card.selected { border-color: var(--kf-primary); box-shadow: 0 0 0 2.5px var(--kf-primary-soft); }
.step-card.disabled { opacity: 0.68; border-style: dashed; }
.step-card.is-step-dragging { opacity: 0.42; }
.step-card.drop-before { box-shadow: 0 -2px 0 0 var(--kf-primary), inset 0 1px 0 0 var(--kf-primary); }
.step-card.drop-after { box-shadow: 0 2px 0 0 var(--kf-primary), inset 0 -1px 0 0 var(--kf-primary); }
.step-grip { opacity: 0.55; flex-shrink: 0; cursor: grab; margin-right: -2px; }

.step-card-hd {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 6px;
  padding: 5px 8px;
  font-size: 11px;
  font-weight: 600;
  background: color-mix(in srgb, var(--node-accent, var(--kf-primary)) 13%, var(--kf-surface));
  color: var(--node-accent, var(--kf-primary));
  border-bottom: 1px solid color-mix(in srgb, var(--node-accent, var(--kf-primary)) 22%, var(--kf-border));
}
.step-card-hd.disabled {
  background: var(--kf-surface-soft);
  color: var(--kf-muted);
  border-bottom-color: var(--kf-border);
}
.step-kind-label { flex: 1; min-width: 0; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
.step-quick-actions {
  display: flex;
  align-items: center;
  gap: 2px;
  background: var(--kf-surface);
  border: 1px solid var(--kf-border);
  border-radius: 5px;
  padding: 1px 3px;
  opacity: 0;
  flex-shrink: 0;
  transition: opacity 0.12s;
}
.step-card:hover .step-quick-actions, .step-card.selected .step-quick-actions { opacity: 1; }
.step-quick-actions button { border: none; background: transparent; cursor: pointer; font-size: 10.5px; color: var(--kf-ink-2); padding: 1px 3px; border-radius: 3px; display: inline-flex; align-items: center; }
.step-quick-actions button:hover { color: var(--kf-primary); background: var(--kf-primary-soft); }
.step-quick-actions .act-disable { color: var(--kf-warn-ink); }
.step-quick-actions .act-enable { color: var(--kf-success-ink); font-weight: 700; }
.step-quick-actions .act-del:hover { color: var(--kf-danger-ink); background: var(--kf-danger-bg); }
.step-idx { font-size: 10.5px; opacity: 0.7; }

.step-card-body { padding: 7px 9px; }
.step-name { font-size: 12px; font-weight: 600; color: var(--kf-ink); overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
.step-name.strike { text-decoration: line-through; color: var(--kf-muted); }
.step-summary { font-size: 11px; color: var(--kf-muted); overflow: hidden; text-overflow: ellipsis; white-space: nowrap; margin-top: 2px; }
.step-badges { display: flex; flex-wrap: wrap; gap: 4px; margin-top: 5px; }
.s-badge { font-size: 10.5px; padding: 0 5px; border-radius: 4px; background: var(--kf-surface-soft); color: var(--kf-ink-2); border: 1px solid var(--kf-border); }
.disabled-badge { background: var(--kf-surface-soft); color: var(--kf-muted); font-weight: 600; }
.if-badge { background: var(--kf-purple-bg); color: var(--kf-purple-ink); border-color: var(--kf-purple-border); font-family: 'JetBrains Mono', Menlo, monospace; }
.warn-badge { background: var(--kf-warn-bg); color: var(--kf-warn-ink); border-color: var(--kf-warn-border); }

.lane-empty { padding: 16px 8px; font-size: 12px; color: var(--kf-muted); text-align: center; }
.append-step-btn { margin-top: 8px; width: 100%; padding: 6px 10px; border-radius: var(--kf-radius-sm); border: 1px solid transparent; background: transparent; color: var(--kf-muted); font-size: 12px; font-weight: 500; cursor: pointer; transition: all 0.14s; }
.append-step-btn:hover { border-color: var(--kf-border); color: var(--kf-primary); background: var(--kf-surface); }

/* 右下角浮动缩放工具条 */
.canvas-dock {
  position: absolute;
  bottom: 14px;
  right: 16px;
  z-index: 30;
  display: inline-flex;
  align-items: center;
  gap: 3px;
  padding: 3px 6px;
  border-radius: 999px;
  background: var(--kf-surface);
  border: 1px solid var(--kf-border-strong);
  box-shadow: 0 6px 20px rgba(0, 0, 0, 0.12);
}
.dock-btn {
  height: 26px;
  min-width: 26px;
  padding: 0 6px;
  border-radius: 999px;
  border: none;
  background: transparent;
  color: var(--kf-ink-2);
  font-size: 11.5px;
  cursor: pointer;
  display: inline-flex;
  align-items: center;
  justify-content: center;
  gap: 4px;
  transition: background-color 0.12s, color 0.12s;
}
.dock-btn:hover { background: var(--kf-surface-soft); color: var(--kf-primary); }
.dock-fit { padding: 0 8px; font-weight: 500; }
.dock-scale { font-size: 11.5px; min-width: 36px; text-align: center; color: var(--kf-ink-2); font-weight: 500; }
.dock-sep { width: 1px; height: 14px; background: var(--kf-border); margin: 0 2px; }

/* 右栏：三段式检查器 */
.inspector-pane { width: 308px; background: var(--kf-surface); border-left: 1px solid var(--kf-border); display: flex; flex-direction: column; flex-shrink: 0; overflow: hidden; }
.ai-dock-pane { position: relative; background: var(--kf-surface); border-left: 1px solid var(--kf-border); display: flex; flex-direction: column; flex-shrink: 0; overflow: hidden; }
.tb-icon-btn.active { background: var(--kf-primary-soft); color: var(--kf-primary); border-color: var(--kf-primary-border); }
.ai-resize-handle { position: absolute; left: -3px; top: 0; bottom: 0; width: 6px; cursor: col-resize; z-index: 20; }
.ai-resize-handle:hover { background: var(--kf-primary-soft); }
.insp-ctx-bar { display: flex; align-items: center; justify-content: space-between; gap: 8px; padding: 7px 12px; border-bottom: 1px solid var(--kf-border); background: var(--kf-surface); font-size: 11.5px; }
.insp-ctx-text { color: var(--kf-ink-2); font-weight: 600; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
.insp-close-btn { border: none; background: transparent; color: var(--kf-muted); cursor: pointer; width: 22px; height: 22px; border-radius: 5px; display: inline-flex; align-items: center; justify-content: center; flex-shrink: 0; }
.insp-close-btn:hover { background: var(--kf-surface-soft); color: var(--kf-ink); }
.insp-tabs { display: grid; grid-template-columns: repeat(3, 1fr); gap: 4px; padding: 6px 8px; background: var(--kf-surface-soft); border-bottom: 1px solid var(--kf-border); }
.insp-tabs button { border: 1px solid transparent; background: transparent; padding: 5px 4px; border-radius: var(--kf-radius-sm); font-size: 12px; font-weight: 500; color: var(--kf-muted); cursor: pointer; transition: all 0.15s; }
.insp-tabs button.active { background: var(--kf-surface); color: var(--kf-primary); border-color: var(--kf-border); font-weight: 600; }
.insp-scroll { flex: 1; overflow-y: auto; padding: 14px; }

.adv-panel { margin-top: 8px; border-radius: var(--kf-radius-sm); border: 1px solid var(--kf-border); background: var(--kf-surface-soft); overflow: hidden; }
.adv-hd { width: 100%; display: flex; align-items: center; justify-content: space-between; gap: 8px; padding: 8px 10px; border: none; background: transparent; cursor: pointer; color: var(--kf-ink-2); font-size: 12px; font-weight: 600; }
.adv-hd:hover { background: var(--kf-surface-hover); }
.adv-hd-title { display: inline-flex; align-items: center; gap: 5px; }
.adv-summary { font-size: 11px; font-weight: 400; color: var(--kf-muted); overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
.adv-body { padding: 10px; border-top: 1px solid var(--kf-border); background: var(--kf-surface); }

.sec-title { font-size: 12px; font-weight: 600; color: var(--kf-ink); margin: 14px 0 8px; padding-top: 10px; border-top: 1px solid var(--kf-border); display: flex; justify-content: space-between; align-items: center; }

.var-tray { margin: 2px 0 12px; border-radius: var(--kf-radius-sm); background: var(--kf-surface-soft); border: 1px solid var(--kf-border); overflow: hidden; }
.var-tray-hd { width: 100%; display: flex; justify-content: space-between; align-items: center; padding: 7px 9px; border: none; background: transparent; cursor: pointer; font-size: 11.5px; font-weight: 600; color: var(--kf-ink-2); }
.var-tray-hd:hover { background: var(--kf-surface-hover); }
.var-tray-title { display: inline-flex; align-items: center; gap: 5px; }
.var-count { font-size: 10.5px; padding: 0 5px; border-radius: 99px; background: var(--kf-surface); border: 1px solid var(--kf-border); color: var(--kf-muted); }
.var-target-tip { font-family: 'JetBrains Mono', Menlo, monospace; color: var(--kf-primary); font-size: 10.5px; font-weight: 500; }
.var-tray-body { display: flex; flex-direction: column; gap: 6px; padding: 0 9px 9px; border-top: 1px dashed var(--kf-border); padding-top: 8px; }
.var-row { display: flex; flex-wrap: wrap; align-items: center; gap: 4px; }
.var-grp { font-size: 10.5px; color: var(--kf-muted); margin-right: 2px; }
.var-chip { font-size: 10.5px; font-family: 'JetBrains Mono', Menlo, monospace; padding: 2px 6px; border-radius: 5px; border: 1px solid var(--kf-border); background: var(--kf-surface); color: var(--kf-ink-2); cursor: pointer; }
.var-chip:hover { border-color: var(--kf-primary); color: var(--kf-primary); }
.var-chip.secret { background: var(--kf-warn-bg); border-color: var(--kf-warn-border); color: var(--kf-warn-ink); }
.var-chip.upstream { background: var(--kf-purple-bg); border-color: var(--kf-purple-border); color: var(--kf-purple-ink); }

.if-presets { display: flex; flex-wrap: wrap; gap: 5px; margin-top: 6px; }
.switch-row { display: flex; align-items: center; justify-content: space-between; font-size: 12px; padding: 6px 0; color: var(--kf-ink-2); }
.insp-step-actions { display: flex; gap: 8px; margin-top: 12px; }

.needs-list { display: flex; flex-direction: column; gap: 6px; }
.needs-item { display: flex; align-items: center; gap: 8px; padding: 7px 9px; border-radius: var(--kf-radius-sm); border: 1px solid var(--kf-border); cursor: pointer; font-size: 12px; }
.needs-item:hover { background: var(--kf-surface-soft); }
.needs-item-name { font-weight: 500; color: var(--kf-ink); }
.needs-item-key { margin-left: auto; font-size: 10.5px; color: var(--kf-muted); }

.tc-grid { display: grid; grid-template-columns: repeat(2, 1fr); gap: 8px; }
.tc-item label { display: block; font-size: 11px; color: var(--kf-muted); margin-bottom: 3px; }
.env-row { display: grid; grid-template-columns: 1fr 72px 1fr 22px; gap: 5px; align-items: center; margin-bottom: 6px; }
.ti-card { border: 1px solid var(--kf-border); border-radius: var(--kf-radius-sm); padding: 6px; margin-bottom: 6px; display: flex; flex-direction: column; gap: 5px; background: var(--kf-surface-soft); }
.ti-row { display: flex; gap: 5px; align-items: center; }
.ti-row > .n-input, .ti-row > .n-select { flex: 1 1 0; min-width: 0; }
.ti-row > .n-checkbox, .ti-row > .n-button { flex: none; }

/* YAML 模式 */
.yaml-pane { flex: 1; display: flex; flex-direction: column; min-width: 0; background: var(--kf-surface); }
.yaml-bar { display: flex; align-items: center; justify-content: space-between; padding: 8px 14px; background: var(--kf-surface-soft); border-bottom: 1px solid var(--kf-border); color: var(--kf-ink-2); font-size: 12px; }
.yaml-errs { padding: 8px 14px; background: var(--kf-danger-bg); border-bottom: 1px solid var(--kf-danger-border); color: var(--kf-danger-ink); font-size: 12px; }
.yaml-err-item { cursor: pointer; padding: 2px 0; }
.yaml-host { flex: 1; min-height: 0; }

/* 浮动节点选择器 */
.picker-backdrop { position: fixed; inset: 0; z-index: 2000; background: transparent; }
.picker-box { position: fixed; width: 300px; max-height: 380px; background: var(--kf-surface); border: 1px solid var(--kf-border-strong); border-radius: var(--kf-radius); box-shadow: 0 20px 45px rgba(0, 0, 0, 0.24); display: flex; flex-direction: column; overflow: hidden; }
.picker-hd { display: flex; align-items: center; justify-content: space-between; padding: 8px 12px; background: var(--kf-surface-soft); border-bottom: 1px solid var(--kf-border); font-size: 12px; font-weight: 600; color: var(--kf-ink); }
.picker-close { border: none; background: transparent; cursor: pointer; color: var(--kf-muted); font-size: 13px; }
.picker-search-wrap { padding: 8px 10px; border-bottom: 1px solid var(--kf-border); }
.picker-list { flex: 1; overflow-y: auto; padding: 8px 10px; display: flex; flex-direction: column; gap: 10px; }
.picker-grp-hd { font-size: 10.5px; font-weight: 600; color: var(--kf-muted); margin-bottom: 4px; padding-left: 2px; }
.picker-item {
  width: 100%;
  display: flex;
  align-items: center;
  gap: 7px;
  padding: 6px 9px;
  margin-bottom: 4px;
  border-radius: var(--kf-radius-sm);
  border: 1px solid var(--kf-border);
  border-left: 3px solid var(--node-accent, var(--kf-primary));
  background: var(--kf-surface);
  color: var(--kf-ink);
  font-size: 12px;
  font-weight: 500;
  cursor: pointer;
  text-align: left;
}
.picker-item:hover { background: color-mix(in srgb, var(--node-accent, var(--kf-primary)) 9%, var(--kf-surface)); }
.picker-item-label { flex: 1; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
.picker-item-kind { font-size: 10.5px; color: var(--kf-muted); }
.picker-empty { padding: 24px 0; text-align: center; font-size: 12px; color: var(--kf-muted); }

.repo-file-list { display: flex; flex-direction: column; gap: 8px; }
.repo-file-item { display: flex; align-items: center; justify-content: space-between; padding: 8px 10px; border-radius: var(--kf-radius-sm); border: 1px solid var(--kf-border); }
.repo-scanning-box { padding: 28px 0; text-align: center; font-size: 12.5px; color: var(--kf-muted); }
</style>
