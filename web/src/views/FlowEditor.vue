<script setup lang="ts">
import { computed, nextTick, onBeforeUnmount, onMounted, reactive, ref, watch } from 'vue'
import { useRoute, useRouter, onBeforeRouteLeave } from 'vue-router'
import { VueFlow, useVueFlow, MarkerType } from '@vue-flow/core'
import { Background } from '@vue-flow/background'
import { Controls } from '@vue-flow/controls'
import { MiniMap } from '@vue-flow/minimap'
import { useDialog, useMessage } from 'naive-ui'
import '@vue-flow/core/dist/style.css'
import '@vue-flow/core/dist/theme-default.css'
import '@vue-flow/controls/dist/style.css'
import '@vue-flow/minimap/dist/style.css'

import FlowNode from '@/components/FlowNode.vue'
import { autoLayout, fromBackendSteps, hasCycle, newStep, toBackendSteps, NODE_KINDS, type FlowStepModel } from '@/flowTypes'
import KfContextMenu, { type CtxItem } from '@/components/KfContextMenu.vue'
import { api, errMsg } from '@/api'
import { confirmDialog } from '@/confirm'
import { createYamlEditor, type YamlEditorHandle } from '@/monaco'

const router = useRouter()
const route = useRoute()
const message = useMessage()
const dialog = useDialog()

const pipelines = ref<any[]>([])
const projects = ref<any[]>([])
const creds = ref<any[]>([])
const members = ref<any[]>([])
const servers = ref<any[]>([])
const customTypes = ref<any[]>([])
const detectedByTool = ref<Record<string, string[]>>({})
const steps = ref<FlowStepModel[]>([])
const jobDefs = ref<any[]>([])
const jobModels = ref<FlowStepModel[][]>([])
const activeJobIdx = ref(0)
const planMode = ref(false)
const expandedJob = ref<number | null>(null)

function syncFormToJob(i: number) {
  const j = jobDefs.value[i]; if (!j) return
  j.toolchain = tcFromForm(); j.env = envObjFromForm(); j.artifacts = [...form.artifacts]
}
function loadFormFromJob(i: number) {
  const j = jobDefs.value[i]; if (!j) return
  if (j.toolchain) {
    form.jdk = j.toolchain.jdk || null; form.maven = j.toolchain.maven || null; form.node = j.toolchain.node || null; form.rust = j.toolchain.rust || null; form.go = j.toolchain.go || null
    const ctc: Record<string, string> = {}
    for (const [k, v] of Object.entries(j.toolchain)) if (!['jdk', 'maven', 'node', 'rust', 'go'].includes(k) && v) ctc[k] = String(v)
    form.customTc = ctc
  }
  if (j.env) form.envRows = Object.entries(j.env).map(([k, v]: any) => String(v).startsWith('cred:') ? { key: k, source: 'cred', value: String(v).slice(5) } : { key: k, source: 'plain', value: String(v) })
  if (j.artifacts) form.artifacts = [...j.artifacts]
}
function syncPlanFlow() {
  const jobs = jobDefs.value
  const n = jobs.length
  const nodes: any[] = []
  const edges: any[] = []
  const marker = { type: MarkerType.ArrowClosed, width: 16, height: 16, color: '#64748b' }
  const link = (id: string, source: string, target: string) => {
    if (!nodes.some(nd => nd.id === source) || !nodes.some(nd => nd.id === target)) return
    edges.push({ id, source, target, type: 'smoothstep', markerEnd: marker, style: { stroke: '#94a3b8', strokeWidth: 1.6 } })
  }
  const idxOfKey = new Map<string, number>()
  jobs.forEach((j, i) => idxOfKey.set(String(j.key || ''), i))
  const memo = new Map<number, number>()
  const layerOf = (i: number, guard: number[]): number => {
    if (memo.has(i)) return memo.get(i)!
    if (guard.includes(i)) return 0
    const needs: string[] = jobs[i]?.needs || []
    const ups = needs.map(k => idxOfKey.get(String(k))).filter((v): v is number => v !== undefined)
    const l = ups.length ? 1 + Math.max(...ups.map(u => layerOf(u, [...guard, i]))) : 0
    memo.set(i, l)
    return l
  }
  const layers: number[][] = []
  for (let i = 0; i < n; i++) { const l = layerOf(i, []); (layers[l] ||= []).push(i) }
  const validLayers = layers.filter(Boolean)
  const layerX: number[] = []
  let cx = 330
  for (const idxs of validLayers) {
    layerX.push(cx)
    const exp = idxs.includes(expandedJob.value as number)
    const cnt = exp ? Math.max(1, (jobModels.value[expandedJob.value as number] || []).length) : 0
    cx += (exp ? cnt * 260 : 250) + 70
  }
  const endX = cx + 20
  const maxLen = Math.max(1, ...validLayers.map(l => l.length))
  const startY = 60 + (maxLen - 1) * 80

  nodes.push({ id: '__start', type: 'workflow', position: { x: 0, y: startY }, data: { name: '开始', kind: 'plan_start', summary: '流程开始', if_expr: '' } })
  nodes.push({ id: '__end', type: 'workflow', position: { x: endX, y: startY }, data: { name: '结束', kind: 'plan_end', summary: '流程结束', if_expr: '' } })

  validLayers.forEach((idxs, li) => {
    idxs.forEach((i, k) => {
      const j = jobs[i]
      const y = 40 + k * 170 + (maxLen - idxs.length) * 85
      const list = jobModels.value[i] || []
      if (expandedJob.value === i && list.length) {
        list.forEach((s, si) => {
          nodes.push({ id: `j${i}__k${si}`, type: 'workflow', position: { x: layerX[li] + si * 260, y }, data: {
            name: s.name, kind: s.kind, summary: stepSummary(s), if_expr: s.if_expr,
            timeout_secs: s.timeout_secs, retries: s.retries, continue_on_error: s.continue_on_error
          } })
        })
      } else {
        nodes.push({ id: 'job__' + i, type: 'workflow', position: { x: layerX[li], y }, data: {
          name: j.name || j.key || ('job ' + (i + 1)), kind: 'plan_job',
          summary: list.map((s: any) => s.name || s.kind || '').filter(Boolean).join(' → '), if_expr: ''
        } })
      }
    })
  })

  const entries = (i: number): string[] => {
    const list = jobModels.value[i] || []
    if (expandedJob.value === i && list.length) {
      const targets = new Set(list.flatMap(s => s.next || []))
      const roots = list.map((s, k) => ({ s, k })).filter(({ s }) => !targets.has(s.id)).map(({ k }) => `j${i}__k${k}`)
      return roots.length ? roots : [`j${i}__k0`]
    }
    return ['job__' + i]
  }
  const exits = (i: number): string[] => {
    const list = jobModels.value[i] || []
    if (expandedJob.value === i && list.length) {
      const ids = list.map((s, k) => ({ s, k })).filter(({ s }) => !(s.next || []).some(t => list.some(x => x.id === t))).map(({ k }) => `j${i}__k${k}`)
      return ids.length ? ids : [`j${i}__k${list.length - 1}`]
    }
    return ['job__' + i]
  }
  // 展开分支内部的步骤连线
  if (expandedJob.value !== null) {
    const list = jobModels.value[expandedJob.value] || []
    const idx = new Map<string, number>()
    list.forEach((s, k) => idx.set(s.id, k))
    list.forEach((s, k) => {
      (s.next || []).map(t => idx.get(t)).filter((v): v is number => v !== undefined).forEach(t => link(`in-${expandedJob.value}-${k}-${t}`, `j${expandedJob.value}__k${k}`, `j${expandedJob.value}__k${t}`))
    })
  }
  // 依赖边：开始 -> 无上游分支；上游退出点 -> 下游入口点；末端分支 -> 结束
  jobs.forEach((_, i) => {
    const hasUp = (jobs[i].needs || []).some((k: string) => idxOfKey.has(String(k)))
    if (!hasUp) entries(i).forEach(e => link(`start-${i}-${e}`, '__start', e))
  })
  jobs.forEach((j, i) => {
    (j.needs || []).forEach((k: string) => {
      const u = idxOfKey.get(String(k))
      if (u === undefined) return
      exits(u).forEach(a => entries(i).forEach(b => link(`dep-${u}-${a}-${i}-${b}`, a, b)))
    })
  })
  jobs.forEach((_, i) => {
    const isNeeded = jobs.some(other => (other.needs || []).some((k: string) => idxOfKey.get(String(k)) === i))
    if (!isNeeded) exits(i).forEach(e => link(`end-${i}-${e}`, e, '__end'))
  })
  vfNodes.value = nodes; vfEdges.value = edges
}
function fitPlanSoon() { setTimeout(() => fitView({ padding: 0.2, duration: 300 }), 80) }
function toggleExpandJob(i: number) {
  if (expandedJob.value === i) {
    syncFormToJob(i)
    expandedJob.value = null
    selectedNodeId.value = ''
  } else {
    if (expandedJob.value !== null) syncFormToJob(expandedJob.value)
    expandedJob.value = i
    activeJobIdx.value = i
    steps.value = jobModels.value[i] || []
    loadFormFromJob(i)
    selectedNodeId.value = ''
  }
  syncPlanFlow()
  fitPlanSoon()
}
const vfNodes = ref<any[]>([])
const vfEdges = ref<any[]>([])
const selectedNodeId = ref('')

const mode = ref<'canvas' | 'yaml'>('canvas')
const editId = ref<string | null>(null)
const saving = ref(false)
const yamlText = ref('')
const yamlError = ref('')
const yamlContainer = ref<HTMLElement | null>(null)
let yamlEditor: YamlEditorHandle | null = null
const dirty = ref(false)
const yamlErrorList = ref<string[]>([])
const hintDismissed = ref(localStorage.getItem('kf_canvas_hint_dismissed') === '1')
let suppressDirty = false

watch(steps, () => { if (!suppressDirty) dirty.value = true }, { deep: true })

function dismissHint() { hintDismissed.value = true; localStorage.setItem('kf_canvas_hint_dismissed', '1') }

function onBeforeUnload(e: BeforeUnloadEvent) { if (dirty.value) { e.preventDefault(); e.returnValue = '' } }
window.addEventListener('beforeunload', onBeforeUnload)
onBeforeRouteLeave(() => {
  if (!dirty.value) return true
  return new Promise<boolean>(resolve => {
    dialog.warning({
      title: '未保存的修改',
      content: '当前工作流有未保存的修改，确定离开吗？',
      positiveText: '确定离开',
      negativeText: '取消',
      onPositiveClick: () => resolve(true),
      onNegativeClick: () => resolve(false),
      onClose: () => resolve(false)
    })
  })
})

const form = reactive<any>({
  name: '', project_id: '', default_branch: 'main',
  trigger: 'manual', target: 'local', target_server: '',
  jdk: null, maven: null, node: null, rust: null, go: null,
  envRows: [] as { key: string; source: 'plain' | 'cred'; value: string }[],
  artifacts: [] as string[], enabled: true, repo_workflow_path: '',
  customTc: {} as Record<string, string>
})
const artifactInput = ref('')
function addArtifact() {
  const v = artifactInput.value.trim()
  if (!v) return
  if (!form.artifacts.includes(v)) form.artifacts.push(v)
  artifactInput.value = ''
}
const localProbe = ref<Record<string, string>>({})
function detectedVer(key: string) {
  const probeKey = key === 'MVN_VER' ? 'maven' : key.replace(/_VER$/, '').toLowerCase()
  const raw = localProbe.value[key] || localProbe.value[probeKey] || ''
  if (!raw) return ''
  if (key === 'JAVA_VER') return (raw.match(/version "(\d+)/) || [])[1] || ''
  if (key === 'MVN_VER') return (raw.match(/Apache Maven (\d+\.\d+)/) || [])[1] || ''
  if (key === 'NODE_VER') return raw.trim().replace(/^v/, '').split('.')[0]
  if (key === 'RUST_VER') return raw.trim().replace(/^rustc /, '').split(' ')[0]
  if (key === 'GO_VER') return (raw.match(/go(\d+\.\d+)/) || [])[1] || ''
  return ''
}
function tcPlaceholder(key: string) { const v = detectedVer(key); return v ? `不限（本机 ${v}）` : '不限' }

watch(form, () => { if (!suppressDirty) dirty.value = true }, { deep: true })

const { onConnect, onNodeDragStop, onNodeClick, onPaneClick, fitView, screenToFlowCoordinate } = useVueFlow()

function stepSummary(s: any): string {
  if (s.kind === 'shell' || s.kind === 'deploy') return s.cmd || ''
  if (s.kind === 'remote_action') return `action: ${s.action_id || '-'}`
  if (s.kind === 'ai_api_test') return s.openapi || 'openapi'
  if (s.kind === 'health_check') return s.base_url || (s.services || []).join(',') || ''
  if (s.kind === 'run_tests') return s.base_url || '项目用例库'
  if (s.kind === 'approval') return s.approvers?.length ? `审批人：${s.approvers.join('、')}` : '暂停等待管理员审批'
  if (s.kind === 'upload') return `${s.local || '*'} → ${s.remote_dir || '服务器默认目录'}`
  return s.script || ''
}

function syncFlow() {
  if (planMode.value) { syncPlanFlow(); return }
  vfNodes.value = steps.value.map(s => ({
    id: s.id, type: 'workflow', position: { ...s.position },
    data: {
      name: s.name, kind: s.kind, summary: stepSummary(s), if_expr: s.if_expr,
      timeout_secs: s.timeout_secs, retries: s.retries, continue_on_error: s.continue_on_error
    }
  }))
  vfEdges.value = steps.value.flatMap(s =>
    (s.next || []).filter(n => steps.value.some(t => t.id === n)).map(n => ({
      id: `${s.id}__${n}`, source: s.id, target: n, type: 'smoothstep',
      markerEnd: { type: MarkerType.ArrowClosed, width: 16, height: 16, color: '#64748b' }, style: { stroke: '#94a3b8', strokeWidth: 1.6 }
    }))
  )
}

watch(steps, () => {
  if (planMode.value && expandedJob.value !== null) jobModels.value[expandedJob.value] = steps.value
  syncFlow()
}, { deep: true })
watch(selectedNodeId, () => syncFlow())

onConnect(params => {
  if (!params.source || !params.target) return
  const sm = String(params.source).match(/^j(\d+)__/)
  if (sm) { const j = Number(sm[1]); expandedJob.value = j; activeJobIdx.value = j; steps.value = jobModels.value[j] || [] }
  const sid = realStepId(params.source); const tid = realStepId(params.target)
  if (!sid || !tid) return
  const src = steps.value.find(s => s.id === sid)
  if (!src || sid === tid) return
  if ((src.next || []).includes(tid)) return
  src.next = [...(src.next || []), tid]
  if (hasCycle(steps.value)) {
    src.next = src.next.filter(x => x !== tid)
    message.warning('不允许形成闭环连线（DAG 工作流必须无环）')
    return
  }
  syncFlow()
  message.success(`已连接 → ${steps.value.find(s => s.id === tid)?.name}`)
})

onNodeDragStop(({ node }) => {
  const rid = realStepId(String(node.id))
  const s = steps.value.find(x => x.id === rid)
  if (s) s.position = { x: node.position.x, y: node.position.y }
})
onNodeClick(({ node }) => {
  const id = String(node.id)
  if (id === '__start' || id === '__end') return
  if (id.startsWith('job__')) { toggleExpandJob(Number(id.slice(5))); return }
  const m = id.match(/^j(\d+)__k(\d+)$/)
  if (m) {
    const i = Number(m[1]); const k = Number(m[2])
    expandedJob.value = i; activeJobIdx.value = i
    steps.value = jobModels.value[i] || []
    selectedNodeId.value = steps.value[k]?.id || ''
    syncPlanFlow()
    return
  }
  selectedNodeId.value = id
})
onPaneClick(() => { selectedNodeId.value = '' })

function onKeydown(e: KeyboardEvent) {
  if ((e.ctrlKey || e.metaKey) && e.key.toLowerCase() === 's') { e.preventDefault(); saveWorkflow(true); return }
  if (mode.value !== 'canvas' || !selectedNodeId.value) return
  const tag = (e.target as HTMLElement)?.tagName || ''
  if (['INPUT', 'TEXTAREA'].includes(tag) || (e.target as HTMLElement)?.isContentEditable) return
  if (e.key === 'Delete' || e.key === 'Backspace') { e.preventDefault(); removeSelectedNode() }
}
window.addEventListener('keydown', onKeydown)

const selectedStep = computed(() => steps.value.find(s => s.id === selectedNodeId.value) || null)

function addNodeAt(kind: string, pos?: { x: number; y: number }, parentId?: string) {
  const ns = newStep(kind)
  const parent = parentId ? steps.value.find(s => s.id === parentId) : null
  if (pos) ns.position = { x: Math.round(pos.x - 90), y: Math.round(pos.y - 45) }
  else if (parent) ns.position = { x: parent.position.x + 300, y: parent.position.y + 30 }
  else ns.position = { x: 160 + (steps.value.length % 5) * 40, y: 160 + (steps.value.length % 5) * 40 }
  if (parent) parent.next = [...(parent.next || []), ns.id]
  steps.value = [...steps.value, ns]
  selectedNodeId.value = ns.id
  mode.value = 'canvas'
  syncFlow()
}
function addNode(kind: string) {
  if (planMode.value && expandedJob.value === null) { message.warning('请先点击要编辑的任务分支节点展开，再添加节点'); return }
  addNodeAt(kind, undefined, selectedStep.value?.id)
}

function removeNode(id: string) {
  if (!id) return
  steps.value = steps.value.filter(s => s.id !== id).map(s => ({ ...s, next: (s.next || []).filter(n => n !== id) }))
  if (selectedNodeId.value === id) selectedNodeId.value = ''
  syncFlow()
}
function removeSelectedNode() { removeNode(selectedNodeId.value) }
function removeEdge(source: string, target: string) {
  const src = steps.value.find(s => s.id === source)
  if (!src) return
  src.next = (src.next || []).filter(n => n !== target)
  syncFlow()
}

function requireExpandedBranch(): boolean {
  if (planMode.value && expandedJob.value === null) { message.warning('请先点击展开一个任务分支再添加节点'); return false }
  return true
}
function insertBeforeStep(kind: string, targetId: string) {
  const list = steps.value
  const target = list.find(s => s.id === targetId)
  if (!target) return
  const ns = newStep(kind)
  const idx = list.indexOf(target)
  list.forEach(s => { if ((s.next || []).includes(target.id)) s.next = (s.next || []).map(x => x === target.id ? ns.id : x) })
  ns.next = [target.id]
  ns.position = { x: target.position.x - 240, y: target.position.y }
  steps.value = [...list.slice(0, idx), ns, ...list.slice(idx)]
  selectedNodeId.value = ns.id
  syncFlow()
}
function prependBranch(kind: string) {
  if (!requireExpandedBranch()) return
  const list = steps.value
  const ns = newStep(kind)
  const targets = new Set(list.flatMap(s => s.next || []))
  const roots = list.filter(s => !targets.has(s.id))
  ns.next = roots.map(r => r.id)
  ns.position = { x: 160, y: roots[0]?.position.y || 160 }
  steps.value = [ns, ...list]
  selectedNodeId.value = ns.id
  syncFlow()
}
function appendBranchEnd(kind: string) {
  if (!requireExpandedBranch()) return
  const list = steps.value
  const terminals = list.filter(s => !(s.next || []).some(t => list.some(x => x.id === t)))
  const ns = newStep(kind)
  ns.position = { x: (terminals[0]?.position.x || 300) + 240, y: terminals[0]?.position.y || 160 }
  if (terminals.length) terminals.forEach(t => { t.next = [...(t.next || []), ns.id] })
  steps.value = [...list, ns]
  selectedNodeId.value = ns.id
  syncFlow()
}

// 画布右键菜单：节点 / 连线 / 空白处分别提供添加、删除、布局操作
const canvasCtx = reactive<{ show: boolean; x: number; y: number; items: CtxItem[]; nodeId: string; jobIdx: number; edge: any; flowPos: any }>({ show: false, x: 0, y: 0, items: [], nodeId: '', jobIdx: -1, edge: null, flowPos: null })
function onDocClick() { canvasCtx.show = false }
document.addEventListener('click', onDocClick)
const addKindChildren = (prefix: string): CtxItem[] => Object.entries(NODE_KINDS).map(([k, v]) => ({ key: prefix + k, label: '+ ' + v.label }))
function realStepId(nodeId: string): string | null {
  const m = String(nodeId).match(/^j(\d+)__k(\d+)$/)
  if (m) { const list = jobModels.value[Number(m[1])] || []; return list[Number(m[2])]?.id || null }
  return nodeId
}
function removeJobBranch(i: number) {
  if (i < 0 || i >= jobDefs.value.length) return
  jobDefs.value.splice(i, 1); jobModels.value.splice(i, 1)
  if (expandedJob.value === i) expandedJob.value = null
  else if (expandedJob.value !== null && expandedJob.value > i) expandedJob.value--
  if (activeJobIdx.value >= jobDefs.value.length) activeJobIdx.value = Math.max(0, jobDefs.value.length - 1)
  selectedNodeId.value = ''
  syncPlanFlow()
  message.success('已删除任务分支（保存后生效）')
}
function showCanvasCtx(e: MouseEvent) {
  if (mode.value !== 'canvas') return
  e.preventDefault(); e.stopPropagation()
  const el = e.target as HTMLElement
  const nodeEl = el.closest('.vue-flow__node') as HTMLElement | null
  const edgeEl = el.closest('.vue-flow__edge') as HTMLElement | null
  canvasCtx.x = Math.max(8, Math.min(e.clientX, window.innerWidth - 200))
  canvasCtx.y = Math.max(8, Math.min(e.clientY, window.innerHeight - 320))
  canvasCtx.jobIdx = -1
  if (nodeEl) {
    const nid = nodeEl.getAttribute('data-id') || ''
    canvasCtx.edge = null
    const jm = nid.match(/^j(\d+)__k(\d+)$/)
    if (jm) {
      const j = Number(jm[1]); const k = Number(jm[2])
      expandedJob.value = j; activeJobIdx.value = j
      steps.value = jobModels.value[j] || []
      loadFormFromJob(j)
      const realId = steps.value[k]?.id || ''
      canvasCtx.nodeId = realId; selectedNodeId.value = realId
      canvasCtx.items = [
        { key: 'edit-node', label: '编辑节点属性' },
        { key: 'insert-before', label: '向前插入（在此节点之前）', children: addKindChildren('before:') },
        { key: 'add-after', label: '+ 添加下游节点', children: addKindChildren('add-after:') },
        { divider: true },
        { key: 'del-node', label: '删除此节点', danger: true }
      ]
    } else if (nid.startsWith('job__')) {
      const j = Number(nid.slice(5))
      canvasCtx.nodeId = ''; canvasCtx.jobIdx = j
      canvasCtx.items = [
        { key: 'toggle-job', label: expandedJob.value === j ? '收起该任务分支' : '展开/编辑该任务分支' },
        { key: 'add-to-job', label: '+ 添加节点到该分支', children: addKindChildren('addjob:') },
        { divider: true },
        { key: 'del-job', label: '删除该任务分支', danger: true }
      ]
    } else if (nid === '__start') {
      canvasCtx.nodeId = ''; canvasCtx.jobIdx = -1
      canvasCtx.items = [{ key: 'prepend', label: '+ 向前添加节点（开始后）', children: addKindChildren('startadd:') }]
    } else if (nid === '__end') {
      canvasCtx.nodeId = ''; canvasCtx.jobIdx = -1
      canvasCtx.items = [{ key: 'append-end', label: '+ 在结束前添加（审批等）', children: addKindChildren('endadd:') }]
    } else {
      canvasCtx.nodeId = nid; selectedNodeId.value = nid
      canvasCtx.items = [
        { key: 'edit-node', label: '编辑节点属性' },
        { key: 'insert-before', label: '向前插入（在此节点之前）', children: addKindChildren('before:') },
        { key: 'add-after', label: '+ 添加下游节点', children: addKindChildren('add-after:') },
        { divider: true },
        { key: 'del-node', label: '删除此节点', danger: true }
      ]
    }
  } else if (edgeEl) {
    const eid = edgeEl.getAttribute('data-id') || ''
    canvasCtx.edge = vfEdges.value.find((x: any) => x.id === eid) || null
    canvasCtx.nodeId = ''
    canvasCtx.items = [{ key: 'del-edge', label: '删除连线', danger: true }]
  } else {
    canvasCtx.nodeId = ''; canvasCtx.edge = null
    const host = (e.currentTarget as HTMLElement).getBoundingClientRect()
    canvasCtx.flowPos = screenToFlowCoordinate({ x: e.clientX - host.left, y: e.clientY - host.top })
    canvasCtx.items = [
      { key: 'add-here', label: '+ 添加节点', children: addKindChildren('add-here:') },
      { divider: true },
      { key: 'auto-layout', label: '自动布局' },
      { key: 'auto-wire', label: '顺序串联' },
      { key: 'fit-view', label: '适应视图' }
    ]
  }
  canvasCtx.show = true
}
function onCanvasCtxSelect(key: string) {
  canvasCtx.show = false
  if (key.startsWith('startadd:')) { prependBranch(key.slice(9)); return }
  if (key.startsWith('endadd:')) { appendBranchEnd(key.slice(7)); return }
  if (key.startsWith('before:')) { insertBeforeStep(key.slice(7), canvasCtx.nodeId); return }
  if (key === 'edit-node') { selectedNodeId.value = canvasCtx.nodeId; return }
  if (key === 'del-node') { if (canvasCtx.nodeId) removeNode(canvasCtx.nodeId); return }
  if (key === 'toggle-job') { toggleExpandJob(canvasCtx.jobIdx); return }
  if (key === 'del-job') { delJobBranch(canvasCtx.jobIdx); return }
  if (key === 'del-edge') {
    if (!canvasCtx.edge) return
    const s = realStepId(canvasCtx.edge.source); const t = realStepId(canvasCtx.edge.target)
    if (!s || !t || s.startsWith('__') || t.startsWith('__')) { message.warning('开始/结束的连线不能删除'); return }
    const mm = String(canvasCtx.edge.source).match(/^j(\d+)__/)
    if (mm) { const j = Number(mm[1]); expandedJob.value = j; activeJobIdx.value = j; steps.value = jobModels.value[j] || [] }
    removeEdge(s, t); return
  }
  if (key.startsWith('add-after:')) {
    if (planMode.value && expandedJob.value === null) { message.warning('请先点击展开任务分支再添加节点'); return }
    addNodeAt(key.slice(10), undefined, canvasCtx.nodeId)
  } else if (key.startsWith('add-here:')) {
    if (planMode.value && expandedJob.value === null) { message.warning('请先点击展开任务分支再添加节点'); return }
    addNodeAt(key.slice(9), canvasCtx.flowPos || undefined)
  } else if (key.startsWith('addjob:')) {
    const j = canvasCtx.jobIdx
    if (expandedJob.value !== j) toggleExpandJob(j)
    const list = jobModels.value[j] || []
    addNodeAt(key.slice(7), undefined, list.length ? list[list.length - 1].id : undefined)
  }
  else if (key === 'auto-layout') doAutoLayout()
  else if (key === 'auto-wire') autoWireChain()
  else if (key === 'fit-view') fitView({ padding: 0.2, duration: 300 })
}
async function delJobBranch(i: number) {
  if (i < 0) return
  const name = jobDefs.value[i]?.name || ''
  if (!await confirmDialog(dialog, { title: '删除任务分支', content: `确认删除任务分支「${name}」？（保存后生效）`, positiveText: '确认删除', negativeText: '取消' })) return
  removeJobBranch(i)
}

function doAutoLayout() {
  steps.value = autoLayout(steps.value)
  syncFlow()
  nextTick(() => fitView({ padding: 0.2, duration: 300 }))
}

function autoWireChain() {
  for (let i = 0; i < steps.value.length - 1; i++) {
    const a = steps.value[i]
    const b = steps.value[i + 1]
    if (!a.next.includes(b.id)) a.next = [...a.next, b.id]
  }
  steps.value = autoLayout(steps.value)
  message.success('已按节点顺序自动串联无连线的节点')
}

function addUpstreamLink(targetId: string) {
  const target = steps.value.find(s => s.id === targetId)
  if (!target || !selectedStep.value || target.id === selectedNodeId.value) return
  if (!selectedStep.value.next.includes(target.id)) selectedStep.value.next.push(target.id)
  if (hasCycle(steps.value)) { selectedStep.value.next = selectedStep.value.next.filter(x => x !== target.id); message.warning('形成环，已取消') }
}

function removeOutEdge(targetId: string) {
  if (selectedStep.value) selectedStep.value.next = selectedStep.value.next.filter(n => n !== targetId)
}

const tcFromForm = () => Object.fromEntries(Object.entries({ jdk: form.jdk, maven: form.maven, node: form.node, rust: form.rust, go: form.go, ...(form.customTc || {}) }).filter(([, v]) => v))
function tcOpts(tool: string, base: string[]) { return [...new Set([...base, ...(detectedByTool.value[tool] || [])])].map(v => ({ label: v, value: v })) }
const envObjFromForm = () => {
  const o: Record<string, string> = {}
  for (const r of form.envRows) if (r.key.trim()) o[r.key.trim()] = r.source === 'cred' && r.value ? `cred:${r.value}` : r.value
  return o
}

// YAML 模式切换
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
    setTimeout(() => yamlEditor?.layout(), 50)
    setTimeout(() => yamlEditor?.layout(), 200)
    setTimeout(() => yamlEditor?.layout(), 500)
  } else {
    const ok = await applyYaml(false)
    if (ok) mode.value = 'canvas'
  }
}

async function refreshYaml(forceGenerate = false) {
  try {
    if (jobDefs.value.length > 1) {
      // 未改过画布时展示仓库原文；画布已改过（dirty）则从画布最新状态生成，避免编辑器与画布不一致
      if (!forceGenerate && !dirty.value && editId.value && form.repo_workflow_path.trim()) {
        const r = await api.get(`/pipelines/${editId.value}/workflow-yaml`)
        yamlText.value = r.content || ''
        yamlErrorList.value = []
        yamlEditor?.setValue(yamlText.value)
        return
      }
      const jobs = jobDefs.value.map((j: any, i: number) => ({
        ...j, key: j.key || j.job_key || ('job-' + (i + 1)),
        steps: toBackendSteps(jobModels.value[i] || [])
      }))
      if (expandedJob.value !== null) { jobs[expandedJob.value] = { ...jobs[expandedJob.value], steps: toBackendSteps(steps.value) } }
      const r = await api.post('/workflows/jobs-to-yaml', { name: form.name || 'workflow', jobs })
      yamlText.value = r.yaml
      yamlErrorList.value = []
      yamlEditor?.setValue(r.yaml)
      return
    }
    const r = await api.post('/workflows/json-to-yaml', {
      name: form.name || 'workflow', steps: toBackendSteps(steps.value), toolchain: tcFromForm(), env: envObjFromForm(), artifacts: form.artifacts, target: form.target
    })
    yamlText.value = r.yaml
    yamlEditor?.setValue(r.yaml)
  } catch (e) { message.error(errMsg(e)) }
}

async function applyYaml(showTip = true): Promise<boolean> {
  yamlError.value = ''; yamlErrorList.value = []
  if (jobDefs.value.length > 1 || /^jobs\s*:/m.test(yamlText.value)) {
    try {
      const r = await api.post('/workflows/yaml-to-jobs', { yaml: yamlText.value })
      const jobs = r.jobs || []
      if (!jobs.length) { message.error('YAML 中未解析出 jobs'); return false }
      jobDefs.value = jobs
      jobModels.value = jobs.map((j: any) => autoLayout(fromBackendSteps(j.steps || [])))
      planMode.value = jobDefs.value.length > 1
      expandedJob.value = null; activeJobIdx.value = 0
      steps.value = jobModels.value[0] || []
      loadFormFromJob(0)
      selectedNodeId.value = ''
      mode.value = 'canvas'
      if (planMode.value) { syncPlanFlow(); fitPlanSoon() } else {
        syncFlow()
        nextTick(() => fitView({ padding: 0.2, duration: 300 }))
      }
      dirty.value = true
      if (showTip) message.success(`YAML 已应用到画布（${jobDefs.value.length} 个任务分支）`)
      return true
    } catch (e) { yamlError.value = errMsg(e); yamlErrorList.value = [errMsg(e)]; yamlEditor?.setErrors([errMsg(e)]); message.error(errMsg(e)); return false }
  }
  try {
    const r = await api.post('/workflows/yaml-to-json', { yaml: yamlText.value })
    const oldPos = new Map(steps.value.map(s => [s.id, s.position]))
    const mapped = fromBackendSteps(r.steps)
    for (const m of mapped) { const p = oldPos.get(m.id); if (p) m.position = p }
    steps.value = autoLayout(mapped)
    const tc = r.toolchain || {}
    form.jdk = tc.jdk || null; form.maven = tc.maven || null; form.node = tc.node || null; form.rust = tc.rust || null; form.go = tc.go || null
    const ctc: Record<string, string> = {}
    for (const [k, v] of Object.entries(tc)) if (!['jdk', 'maven', 'node', 'rust', 'go'].includes(k) && v) ctc[k] = String(v)
    form.customTc = ctc
    if (r.artifacts) form.artifacts = [...r.artifacts]
    if (r.env) {
      form.envRows = Object.entries(r.env).map(([k, v]) => String(v).startsWith('cred:') ? { key: k, source: 'cred', value: String(v).slice(5) } : { key: k, source: 'plain', value: String(v) })
    }
    selectedNodeId.value = ''
    mode.value = 'canvas'
    syncFlow()
    nextTick(() => fitView({ padding: 0.2, duration: 300 }))
    if (showTip) message.success(`YAML 已应用到画布（${steps.value.length} 个节点）`)
    return true
  } catch (e) {
    yamlError.value = errMsg(e)
    yamlErrorList.value = [errMsg(e)]
    yamlEditor?.setErrors([errMsg(e)])
    message.error(errMsg(e))
    return false
  }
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
  mode.value = 'canvas'
  await applyYaml(true)
}
async function bindRepoFileToCanvas(f: any) {
  form.repo_workflow_path = f.path
  showRepoModal.value = false
  message.success(`已绑定仓库文件 ${f.path}：保存后每次手动触发都从该分支读取最新 YAML 执行`)
}

// Dry Run 预检
const dryRunOpen = ref(false)
const dryRunning = ref(false)
const dryResult = ref<any>(null)

async function runDryRun() {
  dryRunOpen.value = true; dryRunning.value = true; dryResult.value = null
  try {
    const payload: any = { toolchain: tcFromForm(), target: form.target }
    if (mode.value === 'yaml' && yamlText.value.trim()) payload.yaml = yamlText.value
    else payload.steps = toBackendSteps(steps.value)
    const r = await api.post('/workflows/dry-run', payload)
    dryResult.value = r
    yamlEditor?.setErrors(r.errors || [])
    if (r.errors?.length) yamlErrorList.value = r.errors
  } catch (e) { dryResult.value = { ok: false, errors: [errMsg(e)], warnings: [], levels: [] }; yamlErrorList.value = [errMsg(e)] } finally { dryRunning.value = false }
}

// 保存与试跑
async function saveWorkflow(showTip = true): Promise<string | null> {
  if (mode.value === 'yaml') {
    const ok = await applyYaml(false)
    if (!ok) return null
  }
  if (!form.name.trim()) { message.warning('请填写工作流名称（顶部工具栏）'); return null }
  if (!form.project_id) { message.warning('请先到任务区创建项目，再创建工作流'); selectedNodeId.value = ''; return null }
  const multiPlan = jobDefs.value.length > 1
  if (!multiPlan && !steps.value.length) { message.warning('画布上至少需要一个节点'); return null }
  saving.value = true
  try {
    const pid = form.project_id
    const payload: any = {
      project_id: pid, name: form.name.trim(), trigger: 'manual', target: form.target, server: form.target_server.trim(),
      steps: toBackendSteps(steps.value), toolchain: tcFromForm(), env: envObjFromForm(), artifacts: form.artifacts, enabled: true,
      repo_workflow_path: form.repo_workflow_path.trim()
    }
    if (multiPlan) {
      if (expandedJob.value !== null) syncFormToJob(expandedJob.value)
      const jobs = jobDefs.value.map((j: any, i: number) => ({ ...j, steps: toBackendSteps(jobModels.value[i] || []) }))
      payload.jobs = jobs; payload.steps = jobs[0]?.steps || []
    }
    let id = editId.value
    if (id) await api.put(`/pipelines/${id}`, payload)
    else { const r = await api.post('/pipelines', payload); id = r.id; editId.value = id }
    dirty.value = false
    if (route.query.new || route.query.clone || route.query.id !== String(id)) router.replace({ path: '/flow-editor', query: { id: String(id) } })
    if (showTip) message.success('工作流已保存')
    loadLists()
    return id
  } catch (e) { message.error(errMsg(e)); return null } finally { saving.value = false }
}

const showRun = ref(false)
const runBranch = ref('main')
const runParamsText = ref('')
const runningNow = ref(false)

async function runWorkflow() {
  const id = await saveWorkflow(false)
  if (!id) return
  const params: Record<string, string> = {}
  for (const line of runParamsText.value.split('\n')) {
    const i = line.indexOf('=')
    if (i > 0) params[line.slice(0, i).trim()] = line.slice(i + 1).trim()
  }
  runningNow.value = true
  try {
    const r = await api.post(`/pipelines/${id}/run`, { branch: runBranch.value || form.default_branch || 'main', params })
    showRun.value = false
    message.success('已触发构建，前往运行详情查看拓扑执行')
    if (r.run_id) router.push(`/runs/${r.run_id}`)
    else router.push(`/builds?id=${r.build_id}`)
  } catch (e) { message.error(errMsg(e)) } finally { runningNow.value = false }
}

async function loadLists() {
  // 首屏只拉快速接口；/targets 工具链探测较慢，后台异步加载不阻塞画布首次渲染
  const [p, pr, c, m, sv, ct] = await Promise.all([api.get('/pipelines'), api.get('/projects'), api.get('/credentials'), api.get('/members'), api.get('/servers'), api.get('/toolchain-types')])
  pipelines.value = p; projects.value = pr; creds.value = c; members.value = m || []; servers.value = sv || []; customTypes.value = ct || []
}
function roleLabel(r: string) { return r === 'admin' ? '管理员' : r === 'member' ? '成员' : r === 'viewer' ? '只读' : r }
const memberOptions = computed(() => members.value.filter((m: any) => m.role !== 'viewer').map((m: any) => ({ label: `${m.username}（${roleLabel(m.role)}）`, value: m.username })))
const sshServerOptions = computed(() => servers.value.filter((s: any) => s.protocol === 'ssh').map((s: any) => ({ label: `${s.name}（${s.host}:${s.port}）`, value: s.id })))
const uploadServerOptions = computed(() => servers.value.filter((s: any) => s.protocol === 'sftp' || s.protocol === 'ftp').map((s: any) => ({ label: `${s.name}（${s.protocol.toUpperCase()} ${s.host}:${s.port}）`, value: s.id })))

function loadFromPipeline(p: any) {
  editId.value = p.id
  const pr = projects.value.find((x: any) => x.id === p.project_id) || {}
  Object.assign(form, {
    name: p.name, project_id: p.project_id, default_branch: pr.default_branch || 'main',
    target: p.target_kind || 'local', target_server: p.target_server || '',
    jdk: p.toolchain?.jdk || null, maven: p.toolchain?.maven || null, node: p.toolchain?.node || null, rust: p.toolchain?.rust || null, go: p.toolchain?.go || null,
    artifacts: [...(p.artifacts || [])], enabled: p.enabled !== false, repo_workflow_path: p.repo_workflow_path || ''
  })
  const ctc: Record<string, string> = {}
  for (const [k, v] of Object.entries(p.toolchain || {})) if (!['jdk', 'maven', 'node', 'rust', 'go'].includes(k) && v) ctc[k] = String(v)
  form.customTc = ctc
  form.envRows = Object.entries(p.env || {}).map(([k, v]) => String(v).startsWith('cred:') ? { key: k, source: 'cred', value: String(v).slice(5) } : { key: k, source: 'plain', value: String(v) })
  jobDefs.value = Array.isArray(p.jobs) ? JSON.parse(JSON.stringify(p.jobs)) : []
  jobModels.value = jobDefs.value.map((j: any) => autoLayout(fromBackendSteps(j.steps || [])))
  activeJobIdx.value = 0
  expandedJob.value = null
  if (jobDefs.value.length > 1) {
    planMode.value = true
    steps.value = jobModels.value[0] || []
    selectedNodeId.value = ''
    syncPlanFlow()
    fitPlanSoon()
  } else {
    planMode.value = false
    const mapped = fromBackendSteps(p.steps || [])
    steps.value = autoLayout(mapped)
    selectedNodeId.value = ''
    syncFlow()
    nextTick(() => fitView({ padding: 0.2, duration: 300 }))
  }
}


const projectName = computed(() => projects.value.find((p: any) => p.id === form.project_id)?.name || '未指定')
watch(() => form.project_id, (pid) => {
  const pr = projects.value.find((p: any) => p.id === pid)
  if (pr) form.default_branch = pr.default_branch || 'main'
})

onMounted(async () => {
  suppressDirty = true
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
    if (p) { loadFromPipeline(p); if (route.query.clone) { editId.value = null; form.name = `${p.name} - 副本` } }
    else { steps.value = [newStep('shell')]; doAutoLayout() }
  } else {
    const firstP = (route.query.project_id && projects.value.find((x: any) => x.id === route.query.project_id)) || projects.value[0]
    if (firstP) Object.assign(form, { project_id: firstP.id, default_branch: firstP.default_branch || 'main' })
    form.name = String(route.query.name || '新建工作流')
    const b = newStep('shell'); b.name = '构建'; b.cmd = 'bash build.sh'; b.next = []
    const d = newStep('deploy'); d.name = '部署'; d.cmd = 'bash deploy.sh'; d.next = []
    b.next = [d.id]
    steps.value = [b, d]
    steps.value = autoLayout(steps.value)
    doAutoLayout()
  }
  if (branchOptions.value.length === 0) loadRepoBranches().catch(() => {})
  await nextTick()
  dirty.value = false
  suppressDirty = false
})

onBeforeUnmount(() => { yamlEditor?.dispose(); yamlEditor = null; document.removeEventListener('click', onDocClick); window.removeEventListener('keydown', onKeydown); window.removeEventListener('beforeunload', onBeforeUnload) })

const envTestCond = "params.ENV == 'test'"
function gotoYamlError(msg: string) { yamlEditor?.gotoError(msg) }
function insertSnippetExample() {
  yamlEditor?.insert(`      - name: 并行A\n        run: echo A\n        group: g1\n      - name: 并行B\n        run: echo B\n        group: g1\n`)
}
</script>

<template>
  <div class="studio">
    <!-- 顶部工作台工具栏 -->
    <div class="studio-bar">
      <n-button size="small" quaternary @click="router.push('/pipelines')">← 返回</n-button>
      <span class="bar-label">工作流名</span>
      <n-input v-model:value="form.name" size="small" class="wf-title-input" placeholder="输入工作流名称" />
      <span class="bar-label">所属项目</span>
      <n-tag size="small" :bordered="false" type="info">{{ projectName }}</n-tag>
      <n-tag v-if="dirty" size="tiny" type="warning" :bordered="false">未保存</n-tag>
      <n-divider vertical />
      <n-radio-group :value="mode" size="small" @update:value="(v: 'canvas' | 'yaml') => switchMode(v)">
        <n-radio-button value="canvas">可视化 DAG 画布</n-radio-button>
        <n-radio-button value="yaml">YAML 工作流</n-radio-button>
      </n-radio-group>
      <div class="spacer"></div>
      <n-button size="small" @click="openRepoModal">仓库 YAML 驱动</n-button>
      <n-button size="small" @click="runDryRun">Dry Run 预检</n-button>
      <n-button size="small" :loading="saving" @click="saveWorkflow(true)" title="Ctrl/Cmd + S">保存</n-button>
      <n-button size="small" type="primary" @click="showRun = true; runBranch = form.default_branch">▶ 保存并试跑</n-button>
    </div>

    <div class="studio-body">
      <!-- 画布视图 -->
      <template v-if="mode === 'canvas'">
        <div class="canvas-wrap">
          <div class="canvas-palette">
            <span class="kf-muted">添加节点（选中某节点后再添加会自动连线）：</span>
            <n-button size="tiny" secondary type="primary" @click="addNode('shell')">+ Shell</n-button>
            <n-button size="tiny" secondary type="warning" @click="addNode('deploy')">+ 部署</n-button>
            <n-button size="tiny" secondary type="success" @click="addNode('health_check')">+ 健康检查</n-button>
            <n-button size="tiny" secondary type="success" @click="addNode('run_tests')">+ API 测试</n-button>
            <n-button size="tiny" secondary type="info" @click="addNode('ai_api_test')">+ AI 测试</n-button>
            <n-button size="tiny" secondary type="warning" @click="addNode('approval')">+ 人工审批</n-button>
            <n-button size="tiny" secondary type="warning" @click="addNode('upload')">+ 上传产物</n-button>
            <n-divider vertical />
            <n-button size="tiny" @click="doAutoLayout">自动布局</n-button>
            <n-button size="tiny" @click="autoWireChain">顺序串联</n-button>
          </div>
          <div v-if="jobDefs.length > 1" class="job-tabs">
            <span class="kf-muted">点击任务节点展开分支；右键步骤可向前/向后插入或删除，右键「开始/结束」可在开始或结束前加节点</span>
          </div>

          <div class="vf-host" @contextmenu="showCanvasCtx">
            <VueFlow v-model:nodes="vfNodes" v-model:edges="vfEdges" class="vf-canvas"
              :min-zoom="0.2" :max-zoom="2" :default-viewport="{ zoom: 0.9, x: 60, y: 60 }" :delete-key-code="['Backspace', 'Delete']">
              <template #node-workflow="nodeProps">
                <FlowNode v-bind="nodeProps" />
              </template>
              <Background pattern-color="#cbd5e1" :gap="20" />
              <Controls position="bottom-left" />
              <MiniMap position="bottom-right" pannable zoomable />
            </VueFlow>
          </div>

          <div v-if="!hintDismissed" class="canvas-hint" :style="{ top: jobDefs.length > 1 ? '92px' : '54px' }">
            拖拽节点移动位置 · 从右侧圆点拉线到目标节点左侧圆点连线 · 右键空白处/节点/连线可添加或删除 · 也可按 Delete 删除
            <span class="hint-close" @click="dismissHint">×</span>
          </div>
          <KfContextMenu :show="canvasCtx.show" :x="canvasCtx.x" :y="canvasCtx.y" :items="canvasCtx.items" @select="onCanvasCtxSelect" />
        </div>

        <!-- 右侧属性面板 -->
        <div class="props-panel">
          <template v-if="selectedStep">
            <div class="panel-hd">
              <b>节点属性</b>
              <n-button size="tiny" text type="primary" @click="selectedNodeId = ''">← 全局配置</n-button>
            </div>
            <n-form label-placement="top" size="small">
              <n-form-item label="节点名称"><n-input v-model:value="selectedStep.name" size="small" /></n-form-item>
              <n-form-item label="节点类型">
                <n-select v-model:value="selectedStep.kind" size="small" :options="[
                  { label: 'Shell 命令 (shell)', value: 'shell' }, { label: '部署脚本 (deploy)', value: 'deploy' },
                  { label: '健康检查 (health_check)', value: 'health_check' }, { label: 'API 用例 (run_tests)', value: 'run_tests' },
                  { label: 'AI 测试 (ai_api_test)', value: 'ai_api_test' }, { label: '远端动作 (remote_action)', value: 'remote_action' },
                  { label: '人工审批 (approval)', value: 'approval' }, { label: 'UI 自动化 (ui_test)', value: 'ui_test' },
                  { label: 'SFTP/FTP 上传 (upload)', value: 'upload' }
                ]" />
              </n-form-item>

              <n-form-item v-if="selectedStep.kind === 'shell' || selectedStep.kind === 'deploy'" label="执行命令 (run)">
                <n-input v-model:value="selectedStep.cmd" type="textarea" :autosize="{ minRows: 3, maxRows: 14 }" class="kf-mono" size="small" placeholder="bash build.sh" />
                <template #feedback><span class="kf-muted">支持多行脚本（Enter 换行），按 bash 整体执行</span></template>
              </n-form-item>
              <n-form-item v-if="selectedStep.kind === 'health_check'" label="健康检查 URL"><n-input v-model:value="selectedStep.base_url" size="small" /></n-form-item>
              <n-form-item v-if="selectedStep.kind === 'health_check'" label="systemd 服务（可空）"><n-input v-model:value="selectedStep.services" size="small" /></n-form-item>
              <n-form-item v-if="selectedStep.kind === 'run_tests'" label="API 测试 base_url"><n-input v-model:value="selectedStep.base_url" size="small" /></n-form-item>
              <n-form-item v-if="selectedStep.kind === 'ai_api_test'" label="OpenAPI 路径">
                <n-input v-model:value="selectedStep.openapi" size="small" style="margin-bottom:6px" />
                <n-input v-model:value="selectedStep.base_url" size="small" placeholder="测试目标 base_url" />
              </n-form-item>
              <n-form-item v-if="selectedStep.kind === 'remote_action'" label="预授权 action_id"><n-input v-model:value="selectedStep.action_id" size="small" /></n-form-item>
              <n-form-item v-if="selectedStep.kind === 'ui_test'" label="Playwright 脚本"><n-input v-model:value="selectedStep.script" size="small" /></n-form-item>
              <n-form-item v-if="selectedStep.kind === 'approval'" label="审批人（留空 = 任意管理员审批）">
                <n-select v-model:value="selectedStep.approvers" multiple filterable size="small" :options="memberOptions"
                  placeholder="选择团队成员（管理员始终可审批，只读成员不可审批）" />
                <template #feedback><span class="kf-muted">只有名单内成员（非只读）或团队管理员可以点批准/拒绝；也可在 YAML 里写 role:member 表示该角色都可审批。</span></template>
              </n-form-item>
              <template v-if="selectedStep.kind === 'upload'">
                <n-form-item label="目标服务器">
                  <n-select v-model:value="selectedStep.server_id" size="small" filterable placeholder="从「服务器管理」选择"
                    :options="uploadServerOptions" />
                  <template #feedback><span class="kf-muted">服务器在「基础设施 → 服务器管理」维护，密码加密存储不回显</span></template>
                </n-form-item>
                <n-form-item label="本地文件（相对工作区，支持 glob）">
                  <n-input v-model:value="selectedStep.local" size="small" class="kf-mono" placeholder="如 kun-spring.tar.gz 或 dist/*" />
                </n-form-item>
                <n-form-item label="远端目录（留空用服务器默认目录）">
                  <n-input v-model:value="selectedStep.remote_dir" size="small" class="kf-mono" placeholder="如 /var/www/releases" />
                </n-form-item>
              </template>
              <n-form-item v-if="selectedStep.kind === 'approval'" label="说明">
                <span class="kf-muted">执行到此节点时构建会挂起（waiting_approval），审批人在构建详情页点批准后继续。</span>
              </n-form-item>

              <div class="sec-title">执行控制</div>
              <n-form-item label="执行条件 if（留空总是执行）">
                <n-input v-model:value="selectedStep.if_expr" size="small" placeholder="params.ENV == 'test'" class="kf-mono" />
                <template #feedback>
                  <div class="kf-flex" style="margin-top:4px">
                    <n-button size="tiny" dashed @click="selectedStep.if_expr = envTestCond">ENV=test</n-button>
                    <n-button size="tiny" dashed @click="selectedStep.if_expr = 'success()'">success()</n-button>
                    <n-button size="tiny" dashed @click="selectedStep.if_expr = 'always()'">always()</n-button>
                  </div>
                </template>
              </n-form-item>
              <div class="kf-flex">
                <n-form-item label="超时(秒)" style="flex:1"><n-input-number v-model:value="selectedStep.timeout_secs" size="small" :min="1" placeholder="默认600" style="width:100%" /></n-form-item>
                <n-form-item label="失败重试" style="flex:1"><n-input-number v-model:value="selectedStep.retries" size="small" :min="0" :max="10" style="width:100%" /></n-form-item>
              </div>
              <n-form-item label="失败继续（容错 continue-on-error）"><n-switch v-model:value="selectedStep.continue_on_error" size="small" /></n-form-item>

              <div class="sec-title">节点连线（下游目标）</div>
              <div class="kf-flex" style="margin-bottom:8px">
                <n-select size="tiny" placeholder="选择要连接到的目标节点" style="flex:1"
                  :options="steps.filter(x => x.id !== selectedNodeId && !(selectedStep?.next || []).includes(x.id)).map(x => ({ label: x.name, value: x.id }))"
                  @update:value="(v: string) => { if (v) addUpstreamLink(v) }" />
              </div>
              <div v-for="nx in selectedStep.next" :key="nx" class="kf-flex" style="justify-content:space-between;font-size:12px;padding:3px 0">
                <span>→ {{ steps.find(s => s.id === nx)?.name || nx }}</span>
                <n-button size="tiny" text type="error" @click="removeOutEdge(nx)">断开</n-button>
              </div>
              <div v-if="!selectedStep.next.length" class="kf-muted">终点节点（无下游连线）</div>
              <n-button size="small" type="error" quaternary style="margin-top:14px" @click="removeSelectedNode">删除此节点</n-button>
            </n-form>
          </template>

          <template v-else>
            <div class="panel-hd"><b>全局配置</b><span class="kf-muted">点击画布节点编辑节点</span></div>
            <n-form label-placement="top" size="small">
              <n-form-item label="所属项目">
                <div><b>{{ projectName }}</b><div class="kf-muted" style="margin-top:2px">项目与代码来源在任务区右键菜单中维护，此处不可编辑</div></div>
              </n-form-item>
              <n-form-item label="执行位置">
                <n-select v-model:value="form.target" size="small" :options="[{ label: '本机执行', value: 'local' }, { label: 'Docker 隔离', value: 'docker' }, { label: '指定服务器（SSH）', value: 'ssh' }]" />
              </n-form-item>
              <n-form-item v-if="form.target === 'ssh'" label="目标服务器">
                <n-select v-model:value="form.target_server" size="small" filterable placeholder="从「服务器管理」选择 SSH 服务器"
                  :options="sshServerOptions" />
                <template #feedback><span class="kf-muted">构建在该服务器上执行（先同步源码到服务器、构建完同步产物回本地）</span></template>
              </n-form-item>
              <n-form-item v-if="form.target === 'remote'" label="目标机"><n-input v-model:value="form.target_server" size="small" /></n-form-item>

              <div class="sec-title">工具链版本 <span class="sec-tip">留空不校验</span></div>
              <div class="tc-grid">
                <div class="tc-item"><label>JDK</label><n-select v-model:value="form.jdk" size="small" clearable :placeholder="tcPlaceholder('JAVA_VER')" :options="tcOpts('java', ['8','11','17','21'])" /></div>
                <div class="tc-item"><label>Maven</label><n-select v-model:value="form.maven" size="small" clearable :placeholder="tcPlaceholder('MVN_VER')" :options="tcOpts('maven', ['3.9','3.8'])" /></div>
                <div class="tc-item"><label>Node.js</label><n-select v-model:value="form.node" size="small" clearable :placeholder="tcPlaceholder('NODE_VER')" :options="tcOpts('node', ['22','24'])" /></div>
                <div class="tc-item"><label>Rust</label><n-select v-model:value="form.rust" size="small" clearable filterable tag :placeholder="tcPlaceholder('RUST_VER')" :options="tcOpts('rust', ['stable','1.98','1.95'])" /></div>
                <div class="tc-item"><label>Go</label><n-select v-model:value="form.go" size="small" clearable filterable tag :placeholder="tcPlaceholder('GO_VER')" :options="tcOpts('go', ['1.24','1.23','1.22'])" /></div>
                <div v-for="ct in customTypes" :key="ct.id" class="tc-item">
                  <label>{{ ct.label }}</label>
                  <n-select v-model:value="form.customTc[ct.key]" size="small" clearable filterable tag :placeholder="`${ct.key} 版本`" :options="tcOpts(ct.key, [])" />
                </div>
              </div>

              <div class="sec-title">环境变量</div>
              <div v-if="!form.envRows.length" class="kf-muted" style="font-size:11px;margin-bottom:6px">暂无环境变量</div>
              <div v-for="(r, i) in form.envRows" :key="i" class="env-row">
                <n-input v-model:value="r.key" size="tiny" placeholder="变量名 KEY" />
                <n-select v-model:value="r.source" size="tiny" :options="[{ label: '明文', value: 'plain' }, { label: '凭据库', value: 'cred' }]" />
                <n-input v-if="r.source === 'plain'" v-model:value="r.value" size="tiny" placeholder="值" />
                <n-select v-else v-model:value="r.value" size="tiny" :options="creds.map((c: any) => ({ label: c.name, value: c.id }))" filterable placeholder="选择加密凭据" />
                <n-button size="tiny" quaternary @click="form.envRows.splice(i, 1)">×</n-button>
              </div>
              <n-button size="tiny" dashed block @click="form.envRows.push({ key: '', source: 'plain', value: '' })">+ 环境变量</n-button>
              <div class="kf-muted" style="margin-top:6px;font-size:11px">值可填 <code>cred:&lt;凭据ID&gt;</code> 引用加密凭据，日志自动脱敏</div>

              <div class="sec-title">制品归档路径</div>
              <div class="kf-flex" style="margin-bottom:6px">
                <n-input v-model:value="artifactInput" size="small" placeholder="输入制品路径，回车添加" class="kf-mono" style="flex:1" @keyup.enter="addArtifact" />
                <n-button size="small" secondary type="primary" @click="addArtifact">添加</n-button>
              </div>
              <div class="kf-flex" style="gap:6px">
                <n-tag v-for="(a, i) in form.artifacts" :key="i" size="small" closable @close="form.artifacts.splice(i, 1)">{{ a }}</n-tag>
                <span v-if="!form.artifacts.length" class="kf-muted">暂无制品路径</span>
              </div>
              <div class="kf-muted" style="margin-top:6px;font-size:11px">支持 glob，如 <code>target/*.jar</code>、<code>dist/</code></div>

              <n-collapse class="adv-collapse">
                <n-collapse-item title="高级配置 · 仓库 YAML 驱动" name="repo">
                  <n-form-item label="仓库内工作流路径（可选）">
                    <n-input v-model:value="form.repo_workflow_path" size="small" placeholder="如 .kunai-flow/deploy.yml" class="kf-mono" />
                  </n-form-item>
                  <div class="kf-muted">填写后：每次手动触发会自动从刚拉取的 Git 代码里读取该 YAML 作为本次执行的工作流（改仓库 YAML 即改流水线）。</div>
                </n-collapse-item>
              </n-collapse>
            </n-form>
          </template>
        </div>
      </template>

      <!-- YAML 模式 -->
      <template v-else>
        <div class="monaco-wrap"><div ref="yamlContainer" class="monaco-host"></div></div>
        <div class="props-panel yaml-side">
          <div class="panel-hd"><b>YAML 工作流（Monaco）</b></div>
          <div class="kf-flex" style="margin-bottom:12px">
            <n-button size="small" type="primary" @click="applyYaml(true)">应用 YAML 到画布</n-button>
            <n-button size="small" @click="refreshYaml">从画布生成</n-button>
          </div>
          <div v-if="yamlErrorList.length" class="yaml-err-list">
            <div v-for="(e, i) in yamlErrorList" :key="i" class="yaml-err-item" @click="gotoYamlError(e)" title="点击定位到出错行">
              ✗ {{ e }} <span style="opacity:.6">↗ 点击定位</span>
            </div>
          </div>
          <n-divider>支持的 GitHub 风格字段</n-divider>
          <div class="kf-muted yaml-help">
            <p><code>jobs.&lt;名&gt;.steps</code>（也兼容顶层 steps）中的每一步支持：</p>
            <p>job 级字段：<code>needs</code>（依赖其它 job，控制先后/并行）、<code>strategy.matrix</code>（展开多个并行 job）、<code>target</code>（local/docker/ssh）、<code>server</code>（服务器名或 ID）、<code>toolchain</code> / <code>env</code> / <code>artifacts</code>。上传步骤可用 <code>uses: kunai/upload</code>。</p>
            <ul>
              <li><code>run: 命令</code> 或 <code>uses: deploy/health-check/api-test/ai-test/remote-action/approval</code></li>
              <li><code>with:</code> 传参（如 health-check 的 url）</li>
              <li><code>id:</code> 节点 ID + <code>next: [目标id]</code> 显式画分叉/汇合连线</li>
              <li><code>if:</code> 条件表达式（如 <code>params.ENV == 'test'</code>）</li>
              <li><code>timeout:</code> 超时秒数、<code>retries:</code> 重试次数、<code>continueOnError: true</code> 失败继续</li>
            </ul>
            <p>输入 <code>Ctrl+Space</code> 触发代码补全片段。</p>
          </div>
          <n-button size="small" dashed block @click="insertSnippetExample">插入分叉并行示例片段</n-button>
        </div>
      </template>
    </div>

    <!-- 仓库 YAML 导入弹窗 -->
    <n-modal v-model:show="showRepoModal" style="width:780px">
      <n-card title="从 Git 仓库读取工作流 YAML" :bordered="false" size="small">
        <div class="kf-flex" style="margin-bottom:12px">
          <span class="kf-muted">仓库分支：</span>
          <n-select v-model:value="form.default_branch" :options="branchOptions" filterable tag size="small" style="width:160px" />
          <n-button size="small" type="primary" secondary :loading="repoScanning" @click="scanRepoFiles">扫描 .kunai-flow/ 与 .github/workflows/</n-button>
        </div>
        <div v-if="!repoFiles.length && !repoScanning" class="kf-muted" style="padding:16px 0">
          未找到工作流 YAML 文件。你可以在仓库里新建 <code>.kunai-flow/build.yml</code> 放入 GitHub 风格工作流配置，之后在这里一键导入或绑定。
        </div>
        <div v-for="f in repoFiles" :key="f.path" class="repo-file-item">
          <div class="kf-flex" style="justify-content:space-between">
            <b class="kf-mono">{{ f.path }}</b>
            <div class="kf-flex">
              <n-button size="tiny" type="primary" secondary @click="importRepoFileToCanvas(f)">载入编辑器</n-button>
              <n-button size="tiny" type="warning" secondary @click="bindRepoFileToCanvas(f)">绑定为触发源（每次触发读仓库）</n-button>
            </div>
          </div>
          <div class="kf-muted" style="margin-top:4px;font-size:12px">{{ f.content.slice(0, 120).replace(/\n/g, ' ') }}…</div>
        </div>
      </n-card>
    </n-modal>

    <!-- Dry Run 预检结果 -->
    <n-modal v-model:show="dryRunOpen" style="width:760px">
      <n-card title="Dry Run 预检报告（不执行构建）" :bordered="false" size="small">
        <div v-if="dryRunning" style="padding:20px">正在检查拓扑、条件语法与本机工具链…</div>
        <template v-else-if="dryResult">
          <n-alert :type="dryResult.ok ? 'success' : 'error'" :bordered="false" style="margin-bottom:12px">
            {{ dryResult.ok ? `预检通过：共 ${dryResult.steps_count} 个节点，可安全执行` : `预检未通过：发现 ${dryResult.errors.length} 个问题` }}
          </n-alert>
          <div v-if="dryResult.errors.length">
            <b style="color:#dc2626">错误</b>
            <div v-for="(e, i) in dryResult.errors" :key="'e'+i" style="color:#dc2626;font-size:12px;padding:2px 0">✗ {{ e }}</div>
          </div>
          <div v-if="dryResult.warnings?.length" style="margin-top:10px">
            <b style="color:#d97706">提醒</b>
            <div v-for="(w, i) in dryResult.warnings" :key="'w'+i" style="color:#b45309;font-size:12px;padding:2px 0">⚠ {{ w }}</div>
          </div>
          <div v-if="dryResult.levels?.length" style="margin-top:14px">
            <b>执行波次拓扑（同一波内的节点并行执行，波与波之间串行）</b>
            <div v-for="(lv, i) in dryResult.levels" :key="i" style="font-size:12px;margin-top:6px">
              <n-tag size="tiny" :bordered="false">第 {{ i + 1 }} 波</n-tag>
              <span style="margin-left:8px">{{ lv.join('  ┃  ') }}</span>
            </div>
          </div>
          <div v-if="dryResult.toolchain_report?.length" style="margin-top:14px">
            <b>本机环境插件实测</b>
            <div v-for="(t, i) in dryResult.toolchain_report" :key="'t'+i" style="font-size:12px;margin-top:4px" class="kf-flex">
              <n-tag size="tiny" :bordered="false" :type="t.ok ? 'success' : 'error'">{{ t.ok ? '匹配' : '不符' }}</n-tag>
              <span>{{ t.tool }}：要求 {{ t.want }}，实测 {{ t.got }}</span>
            </div>
          </div>
        </template>
      </n-card>
    </n-modal>

    <!-- 试跑弹窗 -->
    <n-modal v-model:show="showRun" style="width:480px">
      <n-card title="保存并手动触发试跑" :bordered="false" size="small">
        <n-form label-placement="top" size="small">
          <n-form-item label="构建分支"><n-input v-model:value="runBranch" /></n-form-item>
          <n-form-item label="构建参数（用于条件分支测试，每行 KEY=VALUE）">
            <n-input v-model:value="runParamsText" type="textarea" :rows="3" placeholder="ENV=test&#10;APP_VERSION=1.0.0" />
          </n-form-item>
        </n-form>
        <template #footer><div class="kf-flex" style="justify-content:flex-end">
          <n-button size="small" @click="showRun = false">取消</n-button>
          <n-button size="small" type="primary" :loading="runningNow" @click="runWorkflow">触发并查看执行</n-button>
        </div></template>
      </n-card>
    </n-modal>
  </div>
</template>



<style scoped>
.studio { width: 100vw; height: 100vh; display: flex; flex-direction: column; background: #f8fafc; }
.studio-bar { height: 52px; background: #fff; border-bottom: 1px solid #e2e8f0; display: flex; align-items: center; gap: 10px; padding: 0 14px; flex-shrink: 0; }
.wf-title-input { width: 200px; font-weight: 600; }
.bar-label { font-size: 11px; color: #94a3b8; margin-right: -4px; white-space: nowrap; }
.sec-title { display: flex; align-items: center; justify-content: space-between; font-size: 12px; font-weight: 700; color: #334155; margin: 14px 0 10px; padding-left: 8px; border-left: 3px solid #2563eb; }
.sec-tip { font-size: 11px; color: #94a3b8; font-weight: 400; }
.tc-grid { display: grid; grid-template-columns: 1fr 1fr; gap: 8px 10px; }
.tc-item { display: flex; align-items: center; gap: 6px; }
.tc-item label { width: 52px; text-align: right; flex-shrink: 0; font-size: 11px; color: #64748b; }
.tc-item :deep(.n-select) { flex: 1; min-width: 0; }
.env-row { display: grid; grid-template-columns: 96px 66px 1fr 22px; gap: 6px; align-items: center; margin-bottom: 6px; }
.adv-collapse { margin-top: 14px; }
.adv-collapse :deep(.n-collapse-item__header-main) { font-size: 12px; font-weight: 600; color: #334155; }
.yaml-err-list { margin-bottom: 10px; }
.yaml-err-item { color: #f87171; font-size: 12px; padding: 4px 6px; border-radius: 6px; cursor: pointer; background: #fef2f2; margin-bottom: 4px; }
.yaml-err-item:hover { background: #fee2e2; }
.vue-flow__minimap { width: 140px !important; height: 96px !important; }
.hint-close { margin-left: 8px; cursor: pointer; font-weight: 700; }
.spacer { flex: 1; }
.studio-body { flex: 1; display: flex; min-height: 0; }
.canvas-wrap { flex: 1; position: relative; display: flex; flex-direction: column; min-width: 0; }
.canvas-palette { padding: 8px 12px; background: #fff; border-bottom: 1px solid #e2e8f0; display: flex; align-items: center; gap: 6px; flex-wrap: wrap; z-index: 5; }
.job-tabs { padding: 6px 12px; background: #f8fafc; border-bottom: 1px solid #e2e8f0; display: flex; align-items: center; gap: 6px; flex-wrap: wrap; z-index: 5; }
.vf-host { flex: 1; display: flex; min-height: 0; }
.vf-canvas { flex: 1; height: 100%; }
.canvas-hint { position: absolute; top: 54px; left: 14px; background: rgba(255,255,255,.9); border: 1px solid #e2e8f0; border-radius: 6px; padding: 4px 10px; font-size: 11px; color: #64748b; pointer-events: none; z-index: 5; }
.props-panel { width: 380px; flex-shrink: 0; background: #fff; border-left: 1px solid #e2e8f0; overflow-y: auto; padding: 14px 16px; }
.panel-hd { display: flex; align-items: center; justify-content: space-between; margin-bottom: 14px; font-size: 14px; }
.monaco-wrap { flex: 1; min-width: 0; padding: 0; background: #1e1e1e; }
.monaco-host { width: 100%; height: 100%; }
.yaml-side .yaml-help { font-size: 12px; line-height: 1.6; }
.repo-file-item { border: 1px solid #e2e8f0; border-radius: 8px; padding: 10px 12px; margin-bottom: 8px; }
</style>
