<script setup lang="ts">
import { computed, h, nextTick, onBeforeUnmount, onMounted, reactive, ref, watch } from 'vue'
import { useRoute, useRouter, onBeforeRouteLeave } from 'vue-router'
import { useDialog, useMessage, type DropdownOption } from 'naive-ui'
import {
  ArrowLeft, Undo2, Redo2, Sun, Moon, Palette, Play, Save,
  PanelLeftClose, PanelLeftOpen, PanelRightClose, PanelRightOpen,
  ZoomIn, ZoomOut, Maximize2, HelpCircle, ChevronDown, ChevronRight,
  Check, AlertTriangle, Plus, X, ArrowUp, ArrowDown, Copy
} from 'lucide-vue-next'

import RunWorkflowModal from '@/components/RunWorkflowModal.vue'
import { fromBackendSteps, newStep, toBackendSteps, type FlowStepModel } from '@/flowTypes'
import { api, errMsg } from '@/api'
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
  shell: { label: 'Shell 命令', group: '构建', color: '#2563eb', bg: '#eff6ff', border: '#bfdbfe', defaultCmd: 'bash build.sh' },
  upload: { label: '上传产物', group: '构建', color: '#c2410c', bg: '#fff7ed', border: '#fed7aa', defaultCmd: 'dist/*' },
  run_tests: { label: 'API 用例测试', group: '测试', color: '#059669', bg: '#ecfdf5', border: '#a7f3d0', defaultCmd: 'http://127.0.0.1:8080' },
  ai_api_test: { label: 'AI 接口测试', group: '测试', color: '#7c3aed', bg: '#f5f3ff', border: '#ddd6fe', defaultCmd: 'openapi.yaml' },
  ui_test: { label: 'UI 自动化', group: '测试', color: '#0284c7', bg: '#f0f9ff', border: '#bae6fd', defaultCmd: 'tests/e2e.spec.ts' },
  deploy: { label: '部署脚本', group: '部署', color: '#d97706', bg: '#fffbeb', border: '#fde68a', defaultCmd: 'bash deploy.sh' },
  health_check: { label: '健康检查', group: '部署', color: '#0d9488', bg: '#f0fdfa', border: '#99f6e4', defaultCmd: 'http://127.0.0.1:8080/healthz' },
  remote_action: { label: '预授权动作', group: '部署', color: '#b45309', bg: '#fef3c7', border: '#fcd34d', defaultCmd: 'restart_service' },
  approval: { label: '人工审批', group: '门禁', color: '#ea580c', bg: '#fff7ed', border: '#fdba74', defaultCmd: '等待负责人放行' },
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

// 编辑器核心状态
const editId = ref<string | null>(null)
const mode = ref<'canvas' | 'yaml'>('canvas')
const saving = ref(false)
const dirty = ref(false)
let suppressDirty = true

const paletteCollapsed = ref(false)
const inspectorCollapsed = ref(false)
const varTrayOpen = ref(false)
const canvasScale = ref(1)
const canvasPaneRef = ref<HTMLElement | null>(null)
const repoReadOnly = ref(true)
const inspectorTab = ref<'global' | 'job' | 'step'>('step')
const selectedJobId = ref<string>('')
const selectedStepId = ref<string>('')
const lastFocusedField = ref<'cmd' | 'if'>('cmd')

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
  inputs: [] as InputModel[],
})

const inputTypeOptions = [
  { label: '单行文本 (text)', value: 'text' },
  { label: '多行文本 (textarea)', value: 'textarea' },
  { label: '数字 (number)', value: 'number' },
  { label: '布尔 (boolean)', value: 'boolean' },
  { label: '单选 (choice)', value: 'choice' },
]
const inputsExprHint = '${{ inputs.KEY }}'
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

function pushUndoSnapshot() {
  undoStack.value.push(JSON.stringify(jobs.value))
  if (undoStack.value.length > MAX_UNDO) undoStack.value.shift()
  redoStack.value = []
}

function undoCanvas() {
  if (!undoStack.value.length) return
  redoStack.value.push(JSON.stringify(jobs.value))
  const snap = undoStack.value.pop()!
  jobs.value = JSON.parse(snap)
  ensureSelection()
  scheduleDrawDag()
  message.info('已撤销上一步画布改动')
}

function redoCanvas() {
  if (!redoStack.value.length) return
  undoStack.value.push(JSON.stringify(jobs.value))
  const snap = redoStack.value.pop()!
  jobs.value = JSON.parse(snap)
  ensureSelection()
  scheduleDrawDag()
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
  svgSize.width = Math.max(wrap.scrollWidth, 600)
  svgSize.height = Math.max(wrap.scrollHeight, 320)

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
  if (!suppressDirty) dirty.value = true
  scheduleDrawDag()
}, { deep: true })

watch([inspectorCollapsed, canvasScale], () => {
  scheduleDrawDag()
})

watch(form, () => {
  if (!suppressDirty) dirty.value = true
}, { deep: true })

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

function openInsertPicker(jobId: string, insertIndex: number, ev: MouseEvent) {
  if (isReadOnly.value) return
  ev.stopPropagation()
  const rect = (ev.currentTarget as HTMLElement).getBoundingClientRect()
  const popW = 300
  const popH = 380
  let left = rect.left + rect.width / 2 - popW / 2
  let top = rect.bottom + 8
  if (left + popW > window.innerWidth - 12) left = window.innerWidth - popW - 12
  if (left < 12) left = 12
  if (top + popH > window.innerHeight - 12) top = Math.max(12, rect.top - popH - 8)
  picker.jobId = jobId
  picker.insertIndex = insertIndex
  picker.left = Math.round(left)
  picker.top = Math.round(top)
  picker.query = ''
  picker.open = true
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

// 左侧节点库拖拽 / 点击添加
const draggingKind = ref<string | null>(null)
const dragOverJobId = ref<string | null>(null)

function onPaletteDragStart(kind: string, ev: DragEvent) {
  if (isReadOnly.value) return
  draggingKind.value = kind
  ev.dataTransfer?.setData('text/plain', kind)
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

function onJobDrop(jobId: string, ev: DragEvent) {
  ev.preventDefault()
  dragOverJobId.value = null
  if (isReadOnly.value) return
  const kind = draggingKind.value || ev.dataTransfer?.getData('text/plain')
  draggingKind.value = null
  if (!kind || !NODE_META[kind]) return
  const job = jobs.value.find(j => j.id === jobId)
  if (!job) return
  pushUndoSnapshot()
  const ns = createTypedStep(kind)
  job.steps.push(ns)
  selectedJobId.value = job.id
  selectedStepId.value = ns.id
  inspectorTab.value = 'step'
  message.success(`已拖入「${ns.name}」到 ${job.name}`)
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
  for (const j of jobs.value) {
    if (j.needs?.includes(oldKey)) {
      j.needs = j.needs.map(nk => (nk === oldKey ? cleaned : nk))
    }
  }
}

// 步骤操作：选择、上移、下移、复制、禁用、删除
function selectJob(job: JobModel) {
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
  if (s.kind === 'remote_action') return s.action_id || '（未配置 action_id）'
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
    .map(k => `\${{ inputs.${k} }}`)
})
const envAndSecretChips = computed(() => {
  const fromForm = form.envRows
    .filter(r => r.key.trim())
    .map(r => (r.source === 'cred' ? `\${{ secrets.${r.key.trim()} }}` : `\${{ env.${r.key.trim()} }}`))
  return Array.from(new Set(fromForm))
})
const upstreamVarChips = computed(() => {
  const needs = selectedJob.value?.needs || []
  return needs.flatMap(nk => [`\${{ needs.${nk}.outputs.artifact }}`, `\${{ needs.${nk}.result }}`])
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
  const field: keyof FlowStepModel =
    s.kind === 'shell' || s.kind === 'deploy' ? 'cmd'
      : s.kind === 'health_check' || s.kind === 'run_tests' || s.kind === 'ai_api_test' ? 'base_url'
        : s.kind === 'ui_test' ? 'script'
          : s.kind === 'upload' ? 'local'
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
function tcOpts(tool: string, base: string[]) {
  return [...new Set([...base, ...(detectedByTool.value[tool] || [])])].map(v => ({ label: v, value: v }))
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
      yamlEditor = createYamlEditor(yamlContainer.value, yamlText.value, v => { yamlText.value = v; yamlError.value = '' })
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
    if (jobs.value.length > 1) {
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
        toolchain: j.toolchain || tcFromForm(),
        env: j.env || envObjFromForm(),
        artifacts: j.artifacts || form.artifacts,
        steps: serializeJobSteps(j.steps),
        ...(j.checkout !== undefined ? { checkout: j.checkout } : {}),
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
      }))
      form.inputs = inputsFromBackend(r.inputs)
      selectedJobId.value = jobs.value[0]?.id || ''
      selectedStepId.value = jobs.value[0]?.steps[0]?.id || ''
      mode.value = 'canvas'
      dirty.value = true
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
    dirty.value = true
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
    branchOptions.value = (r.branches || []).map((b: string) => ({ label: b, value: b }))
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
    } else if (jobs.value.length > 1) {
      await refreshYaml(true)
      payload.yaml = yamlText.value
    } else {
      payload.steps = serializeJobSteps(jobs.value[0]?.steps || [])
    }
    const r = await api.post('/workflows/dry-run', payload)
    dryResult.value = r
    yamlEditor?.setErrors(r.errors || [])
    if (r.errors?.length) yamlErrorList.value = r.errors
  } catch (e) {
    dryResult.value = { ok: false, errors: [errMsg(e)], warnings: [], levels: [] }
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
      inputs: inputsToBackend(form.inputs),
    }
    if (multiPlan) {
      const serializedJobs = jobs.value.map((j, i) => ({
        key: j.key || `job_${i + 1}`,
        name: j.name || j.key || `任务分支 ${i + 1}`,
        target: j.target || form.target || 'local',
        target_server: (j.target_server || '').trim(),
        needs: j.needs || [],
        toolchain: j.toolchain || tcFromForm(),
        env: j.env || envObjFromForm(),
        artifacts: j.artifacts || form.artifacts,
        steps: serializeJobSteps(j.steps),
        ...(j.checkout !== undefined ? { checkout: j.checkout } : {}),
      }))
      payload.jobs = serializedJobs
      payload.steps = serializedJobs[0]?.steps || []
    }
    let id = editId.value
    if (id) await api.put(`/pipelines/${id}`, payload)
    else { const r = await api.post('/pipelines', payload); id = r.id; editId.value = id }
    dirty.value = false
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
async function loadLists() {
  const [p, pr, c, m, sv, ct] = await Promise.all([
    api.get('/pipelines'), api.get('/projects'), api.get('/credentials'),
    api.get('/members'), api.get('/servers'), api.get('/toolchain-types'),
  ])
  pipelines.value = p || []; projects.value = pr || []; creds.value = c || []
  members.value = m || []; servers.value = sv || []; customTypes.value = ct || []
}

function roleLabel(r: string) { return r === 'admin' ? '管理员' : r === 'member' ? '成员' : r === 'viewer' ? '只读' : r }
const memberOptions = computed(() => members.value.filter((m: any) => m.role !== 'viewer').map((m: any) => ({ label: `${m.username}（${roleLabel(m.role)}）`, value: m.username })))
const sshServerOptions = computed(() => servers.value.filter((s: any) => s.protocol === 'ssh').map((s: any) => ({ label: `${s.name}（${s.host}:${s.port}）`, value: s.id })))
const uploadServerOptions = computed(() => servers.value.filter((s: any) => s.protocol === 'sftp' || s.protocol === 'ftp').map((s: any) => ({ label: `${s.name}（${s.protocol.toUpperCase()} ${s.host}:${s.port}）`, value: s.id })))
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
  if (e.key === 'Escape' && picker.open) closeInsertPicker()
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

onMounted(async () => {
  suppressDirty = true
  window.addEventListener('keydown', onKeydown)
  window.addEventListener('beforeunload', onBeforeUnload)
  window.addEventListener('resize', scheduleDrawDag)

  api.get('/targets').then(r => {
    localProbe.value = r.local_probe || {}
    const dv: Record<string, string[]> = {}
    for (const i of (r.local_toolchains || [])) (dv[i.tool] ||= []).push(i.version)
    detectedByTool.value = dv
  }).catch(() => {})

  await loadLists()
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
  await nextTick()
  if (stageWrapRef.value) {
    resizeObs = new ResizeObserver(scheduleDrawDag)
    resizeObs.observe(stageWrapRef.value)
  }
  fitCanvasToView(true)
  scheduleDrawDag()
  dirty.value = false
  suppressDirty = false
})

onBeforeUnmount(() => {
  yamlEditor?.dispose()
  yamlEditor = null
  resizeObs?.disconnect()
  if (rafId !== null) cancelAnimationFrame(rafId)
  window.removeEventListener('keydown', onKeydown)
  window.removeEventListener('beforeunload', onBeforeUnload)
  window.removeEventListener('resize', scheduleDrawDag)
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
      <n-button size="small" secondary @click="runDryRun">Dry Run</n-button>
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
        v-if="mode === 'canvas'"
        type="button"
        class="tb-icon-btn"
        :title="inspectorCollapsed ? '展开属性面板' : '收起属性面板'"
        @click="inspectorCollapsed = !inspectorCollapsed"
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

        <!-- 中栏：按 needs 分列的多 Job 并行 DAG 泳道画布 -->
        <main ref="canvasPaneRef" class="canvas-pane">
          <div v-if="stageLayout.hasCycle" class="canvas-alerts">
            <div class="cycle-pill">
              <AlertTriangle :size="13" />
              <span>检测到 Job 依赖闭环，请在右侧「当前分支」检查器中调整 needs</span>
            </div>
          </div>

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
                  <path d="M 0 1.5 L 10 5 L 0 8.5 z" fill="#94a3b8" />
                </marker>
                <marker id="dag-arrow-active" viewBox="0 0 10 10" refX="8.5" refY="5" markerWidth="6.5" markerHeight="6.5" orient="auto-start-reverse">
                  <path d="M 0 1.5 L 10 5 L 0 8.5 z" fill="#2563eb" />
                </marker>
              </defs>
              <g v-for="e in dagEdges" :key="e.id">
                <path v-if="e.active" :d="e.d" fill="none" stroke="rgba(37,99,235,0.16)" stroke-width="6" stroke-linecap="round" />
                <path
                  :d="e.d"
                  fill="none"
                  :stroke="e.active ? '#2563eb' : '#94a3b8'"
                  :stroke-width="e.active ? 2.2 : 1.75"
                  :class="{ 'dag-edge-active': e.active }"
                  :marker-end="e.active ? 'url(#dag-arrow-active)' : 'url(#dag-arrow)'"
                />
              </g>
            </svg>

            <!-- 拓扑列布局 -->
            <div class="dag-row">
              <!-- 开始节点 -->
              <div class="terminal-node start-node">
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
                  class="job-lane"
                  :class="{
                    selected: selectedJobId === job.id,
                    ring: inspectorTab === 'job' && selectedJobId === job.id,
                    'drag-over': dragOverJobId === job.id,
                  }"
                  @dragover.prevent="dragOverJobId = job.id"
                  @dragleave="dragOverJobId === job.id && (dragOverJobId = null)"
                  @drop="onJobDrop(job.id, $event)"
                >
                  <span :data-port-in="job.key" class="dag-port lane-port-in" :class="{ active: selectedJobId === job.id }"></span>
                  <span :data-port-out="job.key" class="dag-port lane-port-out" :class="{ active: selectedJobId === job.id }"></span>

                  <!-- 泳道头部 -->
                  <div class="job-lane-hd" @click="selectJob(job)">
                    <div class="job-lane-meta">
                      <div class="job-lane-title-row">
                        <b class="job-lane-name">{{ job.name }}</b>
                        <span class="job-target-pill">{{ job.target || 'local' }}</span>
                      </div>
                      <div class="job-lane-sub kf-mono">
                        <span>job: {{ job.key }}</span>
                        <span v-if="job.needs?.length" class="needs-pill">needs: {{ job.needs.join(', ') }}</span>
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
                        <div class="step-edge-line"></div>
                        <button
                          v-if="!isReadOnly"
                          type="button"
                          class="edge-insert-btn"
                          title="点击选择并插入节点"
                          @click="openInsertPicker(job.id, si, $event)"
                        >+</button>
                      </div>

                      <div
                        class="step-card"
                        :class="{
                          selected: inspectorTab === 'step' && selectedStepId === step.id,
                          disabled: isStepDisabled(step),
                        }"
                        @click.stop="selectStep(job, step)"
                      >
                        <div
                          class="step-card-hd"
                          :class="{ disabled: isStepDisabled(step) }"
                          :style="{ '--node-accent': NODE_META[step.kind]?.color || 'var(--kf-primary)' }"
                        >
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
                          <span v-else class="step-idx">#{{ si + 1 }}</span>
                        </div>

                        <div class="step-card-body">
                          <div class="step-name" :class="{ strike: isStepDisabled(step) }">{{ step.name || '未命名步骤' }}</div>
                          <div class="step-summary kf-mono">{{ stepSummary(step) }}</div>
                          <div class="step-badges">
                            <span v-if="isStepDisabled(step)" class="s-badge disabled-badge">已禁用 · 跳过</span>
                            <span v-else-if="step.if_expr" class="s-badge if-badge">if</span>
                            <span v-if="step.timeout_secs" class="s-badge">{{ step.timeout_secs >= 60 ? `${Math.round(step.timeout_secs / 60)}m` : `${step.timeout_secs}s` }}</span>
                            <span v-if="step.retries" class="s-badge">重试 {{ step.retries }}</span>
                            <span v-if="step.continue_on_error" class="s-badge warn-badge">容错</span>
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
              <div class="terminal-node end-node">
                <span data-port-in="__end__" class="dag-port port-left"></span>
                <span>结束</span>
              </div>
            </div>
          </div>

          <!-- 浮动缩放与提示工具栏 -->
          <div class="canvas-dock">
            <button type="button" class="dock-btn" title="缩小" @click="zoomCanvas(-0.1)">
              <ZoomOut :size="14" :stroke-width="1.8" />
            </button>
            <span class="dock-scale kf-num">{{ Math.round(canvasScale * 100) }}%</span>
            <button type="button" class="dock-btn" title="放大" @click="zoomCanvas(0.1)">
              <ZoomIn :size="14" :stroke-width="1.8" />
            </button>
            <span class="dock-sep" />
            <button type="button" class="dock-btn dock-fit" title="适应画布宽度" @click="fitCanvasToView(false)">
              <Maximize2 :size="13" :stroke-width="1.8" />
              <span>适应画布</span>
            </button>
            <span class="dock-sep" />
            <n-popover trigger="click" placement="top">
              <template #trigger>
                <button type="button" class="dock-btn" title="画布操作提示">
                  <HelpCircle :size="14" :stroke-width="1.8" />
                </button>
              </template>
              <div class="kf-muted" style="max-width:260px;line-height:1.5">
                画布按 <code class="kf-mono">needs</code> 自动分列并绘制 DAG 连线；拖拽左侧节点或点击连线中的 <b>+</b> 可插入步骤；悬停步骤可复制、禁用或调序。
              </div>
            </n-popover>
          </div>
        </main>

        <!-- 右栏：可折叠三段式检查器（工作流全局 | 当前分支 | 当前步骤） -->
        <aside v-show="!inspectorCollapsed" class="inspector-pane">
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
                  <n-form-item v-if="selectedStep.kind === 'remote_action'" label="预授权 action_id">
                    <n-input v-model:value="selectedStep.action_id" :disabled="isReadOnly" size="small" />
                  </n-form-item>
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
                      <n-input v-model:value="selectedStep.local" :disabled="isReadOnly" size="small" class="kf-mono" placeholder="dist/*" @focus="lastFocusedField = 'cmd'" />
                    </n-form-item>
                    <n-form-item label="远端目录（可空）">
                      <n-input v-model:value="selectedStep.remote_dir" :disabled="isReadOnly" size="small" class="kf-mono" placeholder="/var/www/releases" />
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
                      <span class="var-target-tip">目标: {{ lastFocusedField === 'if' ? 'if 条件' : '执行内容' }}</span>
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

                  <div class="sec-title">执行控制</div>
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
                      v-model:value="selectedJob.target"
                      :disabled="isReadOnly"
                      size="small"
                      :options="[
                        { label: '本机执行 (local)', value: 'local' },
                        { label: 'Docker 容器隔离 (docker)', value: 'docker' },
                        { label: 'SSH 远程服务器 (ssh)', value: 'ssh' },
                      ]"
                    />
                  </n-form-item>
                  <n-form-item v-if="selectedJob.target === 'ssh'" label="目标 SSH 服务器">
                    <n-select v-model:value="selectedJob.target_server" :disabled="isReadOnly" size="small" filterable :options="sshServerOptions" placeholder="选择 SSH 服务器" />
                  </n-form-item>
                  <n-form-item label="拉取代码（needCode）">
                    <n-checkbox
                      :checked="selectedJob.checkout === true"
                      :indeterminate="selectedJob.checkout === undefined"
                      :disabled="isReadOnly"
                      @update:checked="(v: boolean) => (selectedJob!.checkout = v)"
                    >
                      需要拉取代码
                    </n-checkbox>
                    <span class="kf-muted" style="margin-left:8px;font-size:11px">
                      {{ selectedJob.checkout === undefined ? '自动：按步骤类型判断' : selectedJob.checkout ? '总是拉取' : '不拉取代码' }}
                    </span>
                  </n-form-item>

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
                    ]"
                  />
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
              <div v-for="(e, i) in dryResult.errors" :key="i" style="color:#dc2626;font-size:12px;margin-bottom:4px">• {{ e }}</div>
            </div>
            <div v-if="dryResult.warnings?.length" style="margin-bottom:12px">
              <div class="sec-title">警告</div>
              <div v-for="(w, i) in dryResult.warnings" :key="i" style="color:#d97706;font-size:12px;margin-bottom:4px">• {{ w }}</div>
            </div>
            <div v-if="dryResult.levels?.length">
              <div class="sec-title">拓扑执行分层</div>
              <div v-for="(lv, i) in dryResult.levels" :key="i" style="font-size:12px;margin-bottom:4px">
                Stage {{ i + 1 }}：{{ Array.isArray(lv) ? lv.join(' / ') : lv }}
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
.canvas-pane {
  flex: 1;
  overflow: auto;
  padding: 18px 22px 68px;
  background-color: var(--kf-bg);
  background-image: radial-gradient(var(--kf-canvas-dot) 1px, transparent 1px);
  background-size: 20px 20px;
  position: relative;
}
.canvas-alerts { display: flex; flex-wrap: wrap; gap: 8px; margin-bottom: 12px; }
.cycle-pill { display: inline-flex; align-items: center; gap: 6px; padding: 6px 12px; border-radius: var(--kf-radius-sm); background: var(--kf-danger-bg); border: 1px solid var(--kf-danger-border); color: var(--kf-danger-ink); font-size: 11.5px; font-weight: 600; }

.dag-stage-wrap { position: relative; min-width: max-content; padding: 8px 20px 56px 4px; }
.dag-svg { position: absolute; inset: 0; pointer-events: none; overflow: visible; z-index: 1; }
.dag-edge-active { stroke-dasharray: 6 4; animation: dagFlow 1.2s linear infinite; }
@keyframes dagFlow { to { stroke-dashoffset: -20; } }

.dag-row { position: relative; z-index: 2; display: flex; align-items: flex-start; gap: 44px; }

.terminal-node { margin-top: 76px; position: relative; padding: 7px 14px; border-radius: var(--kf-radius); font-size: 12px; font-weight: 600; display: inline-flex; align-items: center; gap: 8px; flex-shrink: 0; }
.start-node { background: var(--kf-primary); color: #fff; box-shadow: 0 2px 8px var(--kf-primary-soft); }
.end-node { background: var(--kf-surface-soft); color: var(--kf-ink-2); border: 1px solid var(--kf-border-strong); }

.dag-port { width: 11px; height: 11px; border-radius: 50%; background: var(--kf-surface); border: 2px solid var(--kf-border-strong); position: absolute; z-index: 3; transition: border-color 0.15s, background-color 0.15s; }
.dag-port.active { border-color: var(--kf-primary); background: var(--kf-primary-soft); }
.port-right { right: -6px; top: 50%; transform: translateY(-50%); }
.port-left { left: -6px; top: 50%; transform: translateY(-50%); }
.lane-port-in { left: -6px; top: 26px; }
.lane-port-out { right: -6px; top: 26px; }

.stage-col { display: flex; flex-direction: column; gap: 16px; flex-shrink: 0; }
.stage-col-hd { display: flex; align-items: center; justify-content: space-between; gap: 8px; padding: 0 2px; }
.stage-badge { font-size: 11px; font-weight: 600; padding: 2px 9px; border-radius: 999px; background: var(--kf-surface-soft); color: var(--kf-ink-2); border: 1px solid var(--kf-border); }
.stage-badge.parallel { background: var(--kf-purple-bg); color: var(--kf-purple-ink); border-color: var(--kf-purple-border); }
.stage-add-btn { border: none; background: transparent; color: var(--kf-primary); font-size: 11px; font-weight: 600; cursor: pointer; padding: 2px 6px; border-radius: 6px; }
.stage-add-btn:hover { background: var(--kf-primary-soft); }

/* Job 泳道容器 */
.job-lane { position: relative; width: 268px; border-radius: var(--kf-radius); border: 1.5px dashed var(--kf-border-strong); background: var(--kf-surface); box-shadow: var(--kf-shadow); transition: border-color 0.15s, box-shadow 0.15s; }
.job-lane.selected { border-style: solid; border-color: var(--kf-primary-border); }
.job-lane.ring { border-style: solid; border-color: var(--kf-primary); box-shadow: 0 0 0 3px var(--kf-primary-soft); }
.job-lane.drag-over { border-color: var(--kf-primary); background: var(--kf-primary-soft); }

.job-lane-hd { display: flex; align-items: flex-start; justify-content: space-between; gap: 8px; padding: 9px 11px; border-bottom: 1px solid var(--kf-border); background: var(--kf-surface-soft); border-radius: calc(var(--kf-radius) - 1px) calc(var(--kf-radius) - 1px) 0 0; cursor: pointer; }
.job-lane-meta { min-width: 0; flex: 1; }
.job-lane-title-row { display: flex; align-items: center; gap: 6px; }
.job-lane-name { font-size: 13px; color: var(--kf-ink); overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
.job-target-pill { font-size: 10.5px; padding: 0 5px; border-radius: 4px; background: var(--kf-surface); border: 1px solid var(--kf-border); color: var(--kf-muted); font-family: 'JetBrains Mono', Menlo, monospace; }
.job-lane-sub { display: flex; flex-wrap: wrap; gap: 6px; margin-top: 3px; font-size: 10.5px; color: var(--kf-muted); }
.needs-pill { background: var(--kf-info-bg); color: var(--kf-info-ink); border: 1px solid var(--kf-info-border); padding: 0 5px; border-radius: 4px; }
.lane-del-btn { border: none; background: transparent; color: var(--kf-muted); cursor: pointer; font-size: 15px; line-height: 1; padding: 2px 4px; border-radius: 4px; }
.lane-del-btn:hover { color: var(--kf-danger-ink); background: var(--kf-danger-bg); }

.job-lane-body { padding: 10px; display: flex; flex-direction: column; align-items: center; }

.step-edge { height: 24px; width: 100%; display: flex; align-items: center; justify-content: center; position: relative; }
.step-edge-line { width: 2px; height: 100%; background: var(--kf-border-strong); }
.edge-insert-btn { position: absolute; width: 18px; height: 18px; border-radius: 50%; border: none; background: var(--kf-primary); color: #fff; font-size: 12px; font-weight: 700; line-height: 1; cursor: pointer; display: flex; align-items: center; justify-content: center; box-shadow: 0 2px 6px var(--kf-primary-soft); opacity: 0.3; transition: opacity 0.15s, transform 0.15s; }
.step-edge:hover .edge-insert-btn, .edge-insert-btn:focus { opacity: 1; transform: scale(1.1); }

/* 步骤卡片 */
.step-card { width: 100%; border-radius: var(--kf-radius-sm); border: 1px solid var(--kf-border); background: var(--kf-surface); overflow: hidden; cursor: pointer; transition: border-color 0.15s, box-shadow 0.15s; }
.step-card:hover { border-color: var(--kf-primary-border); }
.step-card.selected { border-color: var(--kf-primary); box-shadow: 0 0 0 3px var(--kf-primary-soft); }
.step-card.disabled { opacity: 0.72; border-style: dashed; }

.step-card-hd {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 6px;
  padding: 5px 8px;
  font-size: 11px;
  font-weight: 600;
  background: color-mix(in srgb, var(--node-accent, var(--kf-primary)) 11%, var(--kf-surface));
  color: var(--node-accent, var(--kf-primary));
  border-bottom: 1px solid color-mix(in srgb, var(--node-accent, var(--kf-primary)) 18%, var(--kf-border));
}
.step-card-hd.disabled {
  background: var(--kf-surface-soft);
  color: var(--kf-muted);
  border-bottom-color: var(--kf-border);
}
.step-kind-label { overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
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

.lane-empty { padding: 18px 8px; font-size: 12px; color: var(--kf-muted); text-align: center; }
.append-step-btn { margin-top: 9px; width: 100%; padding: 6px 10px; border-radius: var(--kf-radius-sm); border: 1px dashed var(--kf-border-strong); background: transparent; color: var(--kf-muted); font-size: 12px; cursor: pointer; transition: all 0.15s; }
.append-step-btn:hover { border-color: var(--kf-primary); color: var(--kf-primary); background: var(--kf-primary-soft); }

/* 浮动缩放工具条 */
.canvas-dock {
  position: fixed;
  bottom: 16px;
  left: 50%;
  transform: translateX(-50%);
  z-index: 30;
  display: inline-flex;
  align-items: center;
  gap: 4px;
  padding: 4px 6px;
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
.dock-fit { padding: 0 9px; font-weight: 500; }
.dock-scale { font-size: 11.5px; min-width: 38px; text-align: center; color: var(--kf-ink-2); font-weight: 500; }
.dock-sep { width: 1px; height: 14px; background: var(--kf-border); margin: 0 2px; }

/* 右栏：三段式检查器 */
.inspector-pane { width: 312px; background: var(--kf-surface); border-left: 1px solid var(--kf-border); display: flex; flex-direction: column; flex-shrink: 0; overflow: hidden; }
.insp-tabs { display: grid; grid-template-columns: repeat(3, 1fr); gap: 4px; padding: 8px; background: var(--kf-surface-soft); border-bottom: 1px solid var(--kf-border); }
.insp-tabs button { border: 1px solid transparent; background: transparent; padding: 6px 4px; border-radius: var(--kf-radius-sm); font-size: 12px; font-weight: 500; color: var(--kf-muted); cursor: pointer; transition: all 0.15s; }
.insp-tabs button.active { background: var(--kf-surface); color: var(--kf-primary); border-color: var(--kf-border); box-shadow: var(--kf-shadow-sm); font-weight: 600; }
.insp-scroll { flex: 1; overflow-y: auto; padding: 14px; }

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
.yaml-pane { flex: 1; display: flex; flex-direction: column; min-width: 0; background: #0f172a; }
.yaml-bar { display: flex; align-items: center; justify-content: space-between; padding: 8px 14px; background: #1e293b; color: #cbd5e1; font-size: 12px; }
.yaml-errs { padding: 8px 14px; background: rgba(225, 29, 72, 0.15); color: #fda4af; font-size: 12px; }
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
