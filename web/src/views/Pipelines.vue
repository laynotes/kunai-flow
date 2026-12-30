<script setup lang="ts">
import { computed, nextTick, onMounted, onUnmounted, reactive, ref, watch } from 'vue'
import { useRoute, useRouter } from 'vue-router'
import { useDialog, useMessage } from 'naive-ui'
import {
  Plus, Play, MoreHorizontal, PanelLeftClose, PanelLeftOpen,
  ChevronRight, ChevronDown, RefreshCw, Search, FolderGit2, Workflow
} from 'lucide-vue-next'
import KfContextMenu, { type CtxItem } from '@/components/common/KfContextMenu.vue'
import RunWorkflowModal from '@/components/flow/RunWorkflowModal.vue'
import { api, errMsg } from '@/api'
import { branchOptionsFrom } from '@/branch'
import { confirmDialog } from '@/confirm'
import { session } from '@/store'
import { NODE_KINDS } from '@/flowTypes'
import { toLocal, timeAgo } from '@/time'

const route = useRoute()
const router = useRouter()
const message = useMessage()
const dialog = useDialog()
const pipelines = ref<any[]>([])
const projects = ref<any[]>([])
const builds = ref<any[]>([])
const runs = ref<any[]>([])
const environments = ref<any[]>([])
const schedules = ref<any[]>([])
const treeKw = ref(localStorage.getItem('kf_pipelines_treekw') || '')
const collapsed = ref<string[]>([])
const treeCollapsed = ref(localStorage.getItem('kf_pipelines_tree_collapsed') === '1')
watch(treeCollapsed, v => localStorage.setItem('kf_pipelines_tree_collapsed', v ? '1' : '0'))
const wfTab = ref<'overview' | 'history' | 'config'>('config')
const projTab = ref<'overview' | 'runs' | 'settings'>('overview')
const selection = computed<{ kind: 'project' | 'workflow'; id: string }>(() => {
  if (route.query.workflow) return { kind: 'workflow', id: String(route.query.workflow) }
  if (route.query.project) return { kind: 'project', id: String(route.query.project) }
  return { kind: 'project', id: projects.value[0]?.id || '' }
})
function setSelection(kind: 'project' | 'workflow', id: string) {
  if (kind === 'workflow') router.push({ query: { workflow: id } })
  else router.push({ query: id ? { project: id } : {} })
}
watch(treeKw, v => localStorage.setItem('kf_pipelines_treekw', v))

function toggleCollapse(pid: string) {
  const i = collapsed.value.indexOf(pid)
  if (i >= 0) collapsed.value.splice(i, 1); else collapsed.value.push(pid)
}
function hitKw(kw: string, ...vals: string[]) {
  const k = kw.trim().toLowerCase()
  return !k || vals.some(v => String(v || '').toLowerCase().includes(k))
}
const searchRef = ref<any>(null)
function isCollapsed(pid: string) { return !treeKw.value.trim() && collapsed.value.includes(pid) }
function hlParts(text: string) {
  const s = String(text ?? ''), k = treeKw.value.trim().toLowerCase()
  if (!k) return [{ t: s, hit: false }]
  const lower = s.toLowerCase(), out: { t: string; hit: boolean }[] = []
  let i = 0
  while (i < s.length) {
    const j = lower.indexOf(k, i)
    if (j < 0) { out.push({ t: s.slice(i), hit: false }); break }
    if (j > i) out.push({ t: s.slice(i, j), hit: false })
    out.push({ t: s.slice(j, j + k.length), hit: true })
    i = j + k.length
  }
  return out
}
function onSearchEnter() {
  const wfs = treeProjects.value.flatMap(g => g.pipelines)
  if (wfs.length === 1) return selectWorkflow(wfs[0].id, wfs[0].project_id)
  const ps = treeProjects.value.map(g => g.project)
  if (ps.length === 1) return selectProject(ps[0].id)
}
const treeProjects = computed(() => projects.value
  .filter(p => hitKw(treeKw.value, p.name, ...pipelines.value.filter(pl => pl.project_id === p.id).map(pl => pl.name)))
  .map(p => ({ project: p, pipelines: pipelines.value.filter(pl => pl.project_id === p.id && hitKw(treeKw.value, p.name, pl.name)) })))

const selectedProject = computed(() => {
  const pid = selection.value.kind === 'project' ? selection.value.id : pipelines.value.find(pl => pl.id === selection.value.id)?.project_id
  return projects.value.find(p => p.id === pid) || projects.value[0] || null
})
const selectedWorkflow = computed(() => selection.value.kind === 'workflow' ? pipelines.value.find(pl => pl.id === selection.value.id) || null : null)

const wfEnv = ref<Record<string, any>>({})
const wfInputs = ref<any[]>([])
const wfConfigLoading = ref(false)
let wfConfigSeq = 0
const wfEnvEntries = computed(() => Object.entries(wfEnv.value || {}))
const WF_PARAM_TYPES: Record<string, string> = { text: '文本', textarea: '多行文本', number: '数字', boolean: '布尔', choice: '单选' }
function wfParamType(t: string) { return WF_PARAM_TYPES[t] || t || '文本' }
function wfParamDefault(inp: any) {
  const v = inp?.default
  return v === undefined || v === null || v === '' ? '—' : String(v)
}
function wfEnvDisplay(v: any) {
  const s = String(v ?? '')
  return s.startsWith('cred:') ? '（加密凭据）' : s
}
async function loadWfConfig(id: string) {
  const seq = ++wfConfigSeq
  wfConfigLoading.value = true
  try {
    const r = await api.get(`/pipelines/${id}/inputs`)
    if (seq !== wfConfigSeq) return
    wfEnv.value = r.env || {}
    wfInputs.value = Array.isArray(r.inputs) ? r.inputs : []
  } catch {
    /* 接口失败时保留列表数据回显 */
  } finally {
    if (seq === wfConfigSeq) wfConfigLoading.value = false
  }
}
watch(() => selectedWorkflow.value?.id, (id) => {
  const pl = selectedWorkflow.value
  wfEnv.value = { ...(pl?.env || {}) }
  wfInputs.value = Array.isArray(pl?.inputs) ? pl.inputs : []
  if (id) loadWfConfig(id)
}, { immediate: true })

const buildStatusMap: Record<string, { label: string; type: 'success' | 'error' | 'info' | 'primary' | 'warning' }> = {
  queued: { label: '排队中', type: 'info' }, running: { label: '运行中', type: 'primary' },
  waiting_approval: { label: '待审批', type: 'warning' },
  succeeded: { label: '成功', type: 'success' }, failed: { label: '失败', type: 'error' },
  canceled: { label: '已取消', type: 'warning' }, warning: { label: '失败已忽略', type: 'warning' }, skipped: { label: '已跳过', type: 'info' }
}
function projectBuilds(pid: string) { return builds.value.filter(b => b.project_id === pid) }
function pipelineBuilds(plid: string) { return builds.value.filter(b => b.pipeline_id === plid) }
function recentBuilds(plid: string) { return pipelineBuilds(plid).slice(0, 5) }
function projectStats(p: any) {
  const list = projectBuilds(p.id)
  const done = list.filter(b => b.status === 'succeeded' || b.status === 'failed')
  const succ = done.filter(b => b.status === 'succeeded').length
  return { total: list.length, succ, rate: done.length ? Math.round(succ / done.length * 100) : null, last: list[0] || null }
}
function workflowStats(pl: any) {
  const list = pipelineBuilds(pl.id)
  const done = list.filter(b => b.status === 'succeeded' || b.status === 'failed')
  const succ = done.filter(b => b.status === 'succeeded').length
  return { total: list.length, succ, rate: done.length ? Math.round(succ / done.length * 100) : null, last: list[0] || null }
}
function statusDot(plid: string) {
  const st = pipelineBuilds(plid)[0]?.status
  if (st === 'succeeded') return 'ok'
  if (st === 'failed') return 'bad'
  if (st === 'waiting_approval' || st === 'warning') return 'wait'
  if (st === 'running') return 'run'
  if (st === 'queued') return 'queue'
  return 'idle'
}
function envsOf(pid: string) { return environments.value.filter(e => e.project_id === pid) }
function durationText(b: any) {
  if (b.status === 'running' && b.started_at) {
    const ms = Date.now() - new Date(b.started_at.replace(' ', 'T') + 'Z').getTime()
    return isNaN(ms) ? '进行中…' : `进行中 ${Math.max(0, ms / 1000).toFixed(1)}s`
  }
  if (!b.finished_at || !b.started_at) return b.status === 'queued' ? '排队中…' : '—'
  const ms = new Date(b.finished_at.replace(' ', 'T') + 'Z').getTime() - new Date(b.started_at.replace(' ', 'T') + 'Z').getTime()
  return isNaN(ms) ? '—' : `${Math.max(0.1, ms / 1000).toFixed(1)}s`
}
function runDurationText(r: any) {
  const list: any[] = r?.jobs || []
  let maxMs = -1
  for (const j of list) {
    if (!j.finished_at || !j.started_at) continue
    const ms = new Date(j.finished_at.replace(' ', 'T') + 'Z').getTime() - new Date(j.started_at.replace(' ', 'T') + 'Z').getTime()
    if (!isNaN(ms) && ms > maxMs) maxMs = ms
  }
  return maxMs >= 0 ? `${Math.max(0.1, maxMs / 1000).toFixed(1)}s` : (r.status === 'running' ? '进行中' : '—')
}
function jobTargetLabel(j: any) {
  if (j.target === 'ssh') return j.server ? `SSH · ${j.server}` : 'SSH'
  if (j.target === 'agent') return j.server ? `探针 · ${j.server}` : '探针'
  if (j.target === 'docker') return 'Docker'
  return '本机'
}
function jobTargetShort(j: any) {
  if (j.target === 'ssh') return 'SSH'
  if (j.target === 'agent') return 'AG'
  if (j.target === 'docker') return 'DK'
  return ''
}
function nodeGroupColor(kind: string) {
  if (kind === 'shell' || kind === 'upload') return 'var(--kf-node-build)'
  if (kind === 'run_tests' || kind === 'ai_api_test' || kind === 'ui_test') return 'var(--kf-node-test)'
  if (kind === 'deploy' || kind === 'health_check' || kind === 'remote_action') return 'var(--kf-node-deploy)'
  if (kind === 'approval') return 'var(--kf-node-gate)'
  return 'var(--kf-primary)'
}
function openBuild(id?: string) { if (id) router.push('/builds?id=' + id) }
function projectRuns(pid: string) { return runs.value.filter((r: any) => r.project_id === pid).slice(0, 8) }
function workflowRuns(pl: any) { return runs.value.filter((r: any) => r.pipeline_id === pl.id).slice(0, 5) }
const runPlanOpen = ref<Record<string, boolean>>({})
function rawWorkflowJobs(pl: any): any[] { return Array.isArray(pl.jobs) ? pl.jobs : [] }
function jobLayerSorter(jobs: any[]) {
  const byKey = new Map<string, any>(jobs.map((j: any) => [j.key, j]))
  const memo = new Map<string, number>()
  const layerOf = (j: any, guard: string[]): number => {
    if (memo.has(j.key)) return memo.get(j.key)!
    if (guard.includes(j.key)) return 0
    const needs: string[] = j.needs || []
    const vals = needs.map(k => byKey.get(k)).filter(Boolean).map(u => layerOf(u, [...guard, j.key]))
    const l = vals.length ? 1 + Math.max(...vals) : 0
    memo.set(j.key, l)
    return l
  }
  return jobs.map((j, i) => ({ j, l: layerOf(j, []), i })).sort((a, b) => a.l - b.l || a.i - b.i).map(x => x.j)
}
function workflowJobs(pl: any): any[] { return jobLayerSorter(rawWorkflowJobs(pl)) }
function previewStages(pl: any): any[][] {
  const jobs = rawWorkflowJobs(pl)
  if (!jobs.length) return []
  const byKey = new Map<string, any>(jobs.map((j: any) => [j.key, j]))
  const memo = new Map<string, number>()
  const layerOf = (j: any, guard: string[]): number => {
    if (memo.has(j.key)) return memo.get(j.key)!
    if (guard.includes(j.key)) return 0
    const needs: string[] = j.needs || []
    const vals = needs.map(k => byKey.get(k)).filter(Boolean).map(u => layerOf(u, [...guard, j.key]))
    const l = vals.length ? 1 + Math.max(...vals) : 0
    memo.set(j.key, l)
    return l
  }
  const groups = new Map<number, any[]>()
  for (const j of jobs) { const l = layerOf(j, []); if (!groups.has(l)) groups.set(l, []); groups.get(l)!.push(j) }
  return [...groups.keys()].sort((a, b) => a - b).map(k => groups.get(k)!)
}
const collapsedWf = ref<string[]>([])
function isWfCollapsed(id: string) { return collapsedWf.value.includes(id) }
function toggleWfCollapse(id: string) { collapsedWf.value = isWfCollapsed(id) ? collapsedWf.value.filter(x => x !== id) : [...collapsedWf.value, id] }
function latestRunOf(pl: any) { return runs.value.find((r: any) => r.pipeline_id === pl.id) }
function jobStatus(pl: any, j: any): string { const r = latestRunOf(pl); return r?.jobs?.find((x: any) => x.job_key === j.key)?.status || '' }
function jobDot(st: string) { return st === 'succeeded' ? 'ok' : st === 'failed' ? 'bad' : (st === 'running' || st === 'waiting_approval' || st === 'queued') ? 'wait' : 'idle' }
function openJob(pl: any, j: any, pid: string) {
  const r = latestRunOf(pl); const jb = r?.jobs?.find((x: any) => x.job_key === j.key)
  if (r && jb) router.push('/runs/' + r.id + '?job=' + jb.id)
  else selectWorkflow(pl.id, pid)
}
function isRunPlanOpen(r: any, ri: number) { const v = runPlanOpen.value[r.id]; return v === undefined ? ri === 0 : v }
function toggleRunPlan(r: any, ri: number) { runPlanOpen.value = { ...runPlanOpen.value, [r.id]: !isRunPlanOpen(r, ri) } }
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
function approvalLabel(pl: any): string {
  const list = (pl.steps || []).filter((s: any) => s.kind === 'approval')
  if (!list.length) return '—'
  const names = list.flatMap((s: any) => s.approvers || [])
  return names.length ? names.join('、') + '（管理员始终可审批）' : '任意管理员'
}
// 按拓扑深度分列展示，分叉并排显示在同一列
function flowColumns(p: any): any[][] {
  const steps: any[] = p.steps || []
  if (!steps.length) return []
  const ids = new Map(steps.map((s: any, i: number) => [s.id || `n${i}`, i]))
  const explicit = steps.some((s: any) => Array.isArray(s.next))
  const parentsOf = (i: number) => {
    if (explicit) return steps.flatMap((s: any, j: number) => (Array.isArray(s.next) ? s.next : []).map((t: string) => ids.get(t)).filter((x: any) => x === i).map(() => j))
    return i === 0 ? [] : [i - 1]
  }
  const memo: number[] = []
  const depthOf = (i: number, guard: number[]): number => {
    if (memo[i] !== undefined) return memo[i]
    if (guard.includes(i)) return 0
    const ps = parentsOf(i).filter(x => x !== undefined) as number[]
    const d = ps.length ? 1 + Math.max(...ps.map(x => depthOf(x, [...guard, i]))) : 0
    memo[i] = d
    return d
  }
  steps.forEach((_, i) => depthOf(i, []))
  const maxD = Math.max(...memo)
  const cols: any[][] = []
  for (let d = 0; d <= maxD; d++) cols.push(steps.filter((_: any, i: number) => memo[i] === d))
  return cols
}

const lastLoadedAt = ref(0)
const refreshedAt = ref(Date.now())
const loadError = ref('')
const refreshing = ref(false)
async function load(silent = false) {
  try {
    const [p, pr, b, sch, env, rn] = await Promise.all([api.get('/pipelines'), api.get('/projects'), api.get('/builds?limit=5000'), api.get('/scheduler/jobs'), api.get('/environments'), api.get('/runs?limit=50')])
    pipelines.value = p; projects.value = pr; builds.value = b; schedules.value = sch; environments.value = env; runs.value = rn || []
    loadError.value = ''
    if (route.query.workflow && !p.some((x: any) => x.id === route.query.workflow)) {
      router.replace({ query: pr.length ? { project: pr[0].id } : {} })
    } else if (route.query.project && !pr.some((x: any) => x.id === route.query.project)) {
      router.replace({ query: pr.length ? { project: pr[0].id } : {} })
    }
  } catch (e) { loadError.value = errMsg(e); if (!silent) message.error(errMsg(e)) }
  finally { lastLoadedAt.value = Date.now(); refreshedAt.value = Date.now() }
}
const updatedText = computed(() => {
  if (!lastLoadedAt.value) return ''
  const s = Math.max(0, Math.round((refreshedAt.value - lastLoadedAt.value) / 1000))
  return s < 2 ? '刚刚更新' : `${s} 秒前更新`
})
async function refreshNow() { refreshing.value = true; await load(); refreshing.value = false }
const CRON_LABELS: Record<string, string> = {
  '*/1 * * * *': '每分钟', '*/5 * * * *': '每 5 分钟', '*/10 * * * *': '每 10 分钟',
  '0 * * * *': '每小时', '0 2 * * *': '每天 02:00', '0 9 * * 1-5': '工作日 09:00'
}
function cronLabel(expr: string) { return CRON_LABELS[expr] || expr }
function cronBadges(p: any): string[] {
  return schedules.value.filter((j: any) => j.pipeline_id === p.id && j.enabled).map((j: any) => `⏰ ${cronLabel(j.cron_expr)}`)
}
async function copyText(t: string, tip = '已复制') {
  try { await navigator.clipboard.writeText(t); message.success(tip) } catch { message.warning('复制失败，请手动复制') }
}
let timer: number | undefined
function onDocClick() { ctx.show = false }
function onKeydown(e: KeyboardEvent) {
  if (e.key === 'Escape' && ctx.show) { ctx.show = false; return }
  const t = e.target as HTMLElement | null
  if (e.key === '/' && !(t && (t.tagName === 'INPUT' || t.tagName === 'TEXTAREA' || t.isContentEditable))) {
    e.preventDefault(); searchRef.value?.focus()
  }
}
function onScrollClose() { if (ctx.show) ctx.show = false }

// 编排拓扑真实 SVG 贝塞尔连线与悬停高亮
const topoWrapRef = ref<HTMLElement | null>(null)
const hoverTopoJob = ref('')
const topoSvg = reactive({ w: 720, h: 240 })
const topoEdges = ref<Array<{ id: string; d: string; active: boolean }>>([])
let topoResizeObs: ResizeObserver | null = null
let topoRaf: number | null = null

const relatedTopoKeys = computed(() => {
  const hk = hoverTopoJob.value
  const pl = selectedWorkflow.value
  const out = new Set<string>()
  if (!hk || !pl) return out
  const jobs = rawWorkflowJobs(pl)
  out.add(hk)
  const target = jobs.find((j: any) => j.key === hk)
  for (const nk of target?.needs || []) out.add(nk)
  for (const j of jobs) {
    if ((j.needs || []).includes(hk)) out.add(j.key)
  }
  return out
})

function drawTopoEdges() {
  const wrap = topoWrapRef.value
  const pl = selectedWorkflow.value
  if (!wrap || !pl || workflowJobs(pl).length <= 1) { topoEdges.value = []; return }
  const stages = previewStages(pl)
  if (stages.length <= 1) { topoEdges.value = []; return }

  const wrapRect = wrap.getBoundingClientRect()
  topoSvg.w = Math.max(wrap.scrollWidth, wrap.clientWidth, 400)
  topoSvg.h = Math.max(wrap.scrollHeight, 120)

  const byKey = new Map<string, any>()
  for (const st of stages) for (const j of st) byKey.set(j.key, j)

  const raw: Array<{ from: string; to: string; active: boolean }> = []
  const hk = hoverTopoJob.value
  stages.forEach((stage, si) => {
    if (si === 0) return
    for (const j of stage) {
      const validNeeds = (j.needs || []).filter((nk: string) => byKey.has(nk) && nk !== j.key)
      const sources = validNeeds.length ? validNeeds : stages[si - 1].map((p: any) => p.key)
      for (const fk of sources) {
        raw.push({ from: fk, to: j.key, active: !!hk && (hk === fk || hk === j.key) })
      }
    }
  })

  function portPos(key: string, side: 'in' | 'out') {
    const el = wrap!.querySelector(`[data-st-${side}="${CSS.escape(key)}"]`) as HTMLElement | null
    if (!el) return null
    const r = el.getBoundingClientRect()
    return {
      x: r.left - wrapRect.left + wrap!.scrollLeft + r.width / 2,
      y: r.top - wrapRect.top + wrap!.scrollTop + r.height / 2
    }
  }

  raw.sort((a, b) => Number(a.active) - Number(b.active))
  const edges: Array<{ id: string; d: string; active: boolean }> = []
  for (const e of raw) {
    const p1 = portPos(e.from, 'out')
    const p2 = portPos(e.to, 'in')
    if (!p1 || !p2) continue
    const dx = Math.max(22, Math.abs(p2.x - p1.x) * 0.52)
    const d = `M ${p1.x.toFixed(1)} ${p1.y.toFixed(1)} C ${(p1.x + dx).toFixed(1)} ${p1.y.toFixed(1)}, ${(p2.x - dx).toFixed(1)} ${p2.y.toFixed(1)}, ${(p2.x - 3).toFixed(1)} ${p2.y.toFixed(1)}`
    edges.push({ id: `${e.from}->${e.to}`, d, active: e.active })
  }
  topoEdges.value = edges
}

function scheduleDrawTopo() {
  if (topoRaf !== null) cancelAnimationFrame(topoRaf)
  topoRaf = requestAnimationFrame(() => {
    topoRaf = null
    nextTick(() => drawTopoEdges())
  })
}

watch(topoWrapRef, (el) => {
  topoResizeObs?.disconnect()
  topoResizeObs = null
  if (el) {
    topoResizeObs = new ResizeObserver(scheduleDrawTopo)
    topoResizeObs.observe(el)
    scheduleDrawTopo()
  }
})
watch([selectedWorkflow, wfTab, treeCollapsed, hoverTopoJob], scheduleDrawTopo)

onMounted(() => {
  load()
  timer = window.setInterval(() => { refreshedAt.value = Date.now(); load(true) }, 5000)
  document.addEventListener('click', onDocClick)
  window.addEventListener('keydown', onKeydown)
  window.addEventListener('scroll', onScrollClose, true)
  window.addEventListener('resize', onScrollClose)
  window.addEventListener('resize', scheduleDrawTopo)
})
onUnmounted(() => {
  if (timer) clearInterval(timer)
  topoResizeObs?.disconnect()
  if (topoRaf !== null) cancelAnimationFrame(topoRaf)
  document.removeEventListener('click', onDocClick)
  window.removeEventListener('keydown', onKeydown)
  window.removeEventListener('scroll', onScrollClose, true)
  window.removeEventListener('resize', onScrollClose)
  window.removeEventListener('resize', scheduleDrawTopo)
})

function selectProject(id: string) { setSelection('project', id); ctx.show = false }
function selectWorkflow(id: string, pid?: string) { if (pid) collapsed.value = collapsed.value.filter(x => x !== pid); setSelection('workflow', id); ctx.show = false }
function openFlowEditor(id?: string, nodeId?: string) { router.push(id ? `/flow-editor?id=${id}${nodeId ? '&node=' + encodeURIComponent(nodeId) : ''}` : '/flow-editor?new=1') }

// 右键菜单
const ctx = reactive<{ show: boolean; x: number; y: number; items: CtxItem[]; obj: any }>({ show: false, x: 0, y: 0, items: [], obj: null })
function ctxItemsFor(kind: 'project' | 'workflow' | 'blank', _obj?: any): CtxItem[] {
  if (kind === 'project') return [
    { key: 'new-wf', label: '+ 新建工作流' },
    { divider: true },
    { key: 'edit-proj-note', label: '编辑名称与备注' },
    { key: 'edit-proj', label: '编辑项目配置' },
    { key: 'copy-repo', label: '复制仓库地址' },
    ...(session.role === 'admin' ? [{ divider: true }, { key: 'del-proj', label: '删除项目', danger: true }] : [])
  ]
  if (kind === 'workflow') return [
    { key: 'edit-wf', label: '画布 / YAML 编辑' },
    { key: 'run-wf', label: '手动触发' },
    { divider: true },
    { key: 'rename-wf', label: '重命名工作流' },
    { key: 'clone-wf', label: '克隆工作流' },
    ...(session.role === 'admin' ? [{ divider: true }, { key: 'del-wf', label: '删除工作流', danger: true }] : [])
  ]
  return [{ key: 'new-proj', label: '+ 新建项目' }]
}
function showCtx(e: MouseEvent, kind: 'project' | 'workflow' | 'blank', obj?: any) {
  e.preventDefault(); e.stopPropagation()
  ctx.obj = obj; ctx.items = ctxItemsFor(kind, obj)
  ctx.x = Math.max(8, Math.min(e.clientX, window.innerWidth - 200))
  ctx.y = Math.max(8, Math.min(e.clientY, window.innerHeight - 260))
  ctx.show = true
}
function openCtxAt(e: MouseEvent, kind: 'project' | 'workflow', obj: any) {
  e.preventDefault(); e.stopPropagation()
  const r = (e.currentTarget as HTMLElement).getBoundingClientRect()
  ctx.obj = obj; ctx.items = ctxItemsFor(kind, obj)
  ctx.x = Math.max(8, Math.min(r.left - 150, window.innerWidth - 200))
  ctx.y = Math.max(8, Math.min(r.bottom + 2, window.innerHeight - 260))
  ctx.show = true
}
function onCtxSelect(key: string) {
  const obj = ctx.obj
  ctx.show = false
  if (key === 'new-proj') openProjectModal()
  else if (key === 'new-wf') openNewInProject(obj)
  else if (key === 'edit-proj-note') openProjQuick(obj)
  else if (key === 'edit-proj') openProjectModal(obj)
  else if (key === 'copy-repo') copyText(obj.repo_url || obj.local_dir || '', '仓库地址已复制')
  else if (key === 'del-proj') confirmDeleteProject(obj)
  else if (key === 'edit-wf') openFlowEditor(obj.id)
  else if (key === 'run-wf') openRun(obj)
  else if (key === 'rename-wf') openRename(obj)
  else if (key === 'clone-wf') clonePipeline(obj)
  else if (key === 'del-wf') delPipeline(obj)
}

function pipelineBody(p: any, patch: Record<string, any> = {}) {
  return {
    project_id: p.project_id, name: p.name, trigger: p.trigger_kind, target: p.target_kind,
    server: p.target_server, steps: p.steps, toolchain: p.toolchain, env: p.env,
    artifacts: p.artifacts, enabled: p.enabled, repo_workflow_path: p.repo_workflow_path,
    ...patch
  }
}

const showRename = ref(false)
const renameTarget = ref<any>(null)
const renameName = ref('')
const renameSaving = ref(false)
const renameInputRef = ref<any>(null)
function openRename(p: any) {
  renameTarget.value = p
  renameName.value = p.name
  showRename.value = true
  nextTick(() => renameInputRef.value?.focus())
}
async function saveRename() {
  const name = renameName.value.trim()
  if (!name) return message.warning('请填写工作流名称')
  const p = renameTarget.value
  if (name === p.name) { showRename.value = false; return }
  renameSaving.value = true
  try {
    await api.put(`/pipelines/${p.id}`, pipelineBody(p, { name }))
    message.success('工作流名称已更新')
    showRename.value = false
    load()
  } catch (e) { message.error(errMsg(e)) } finally { renameSaving.value = false }
}

const toggling = ref<string[]>([])
async function toggleEnabled(p: any, enabled: boolean) {
  if (toggling.value.includes(p.id)) return
  toggling.value = [...toggling.value, p.id]
  try {
    await api.put(`/pipelines/${p.id}`, pipelineBody(p, { enabled }))
    p.enabled = enabled
    message.success(enabled ? `已启用「${p.name}」` : `已停用「${p.name}」`)
  } catch (e) { message.error(errMsg(e)); load(true) }
  finally { toggling.value = toggling.value.filter(x => x !== p.id) }
}

// 新建/编辑项目弹窗
const showProjModal = ref(false)
const editProjId = ref<string | null>(null)
const projSaving = ref(false)
const projGoFlow = ref(true)
const syncRepoWf = ref(true)
const syncing = ref(false)
const projForm = ref({ name: '', note: '', codeMode: 'git', repo_url: '', local_dir: '', default_branch: 'main', git_token: '', checkout_mode: 'server' as 'server' | 'node' })
const editProjHasToken = ref(false)
const projBranchOptions = ref<{ label: string; value: string }[]>([
  { label: 'main', value: 'main' }, { label: 'master', value: 'master' },
  { label: 'dev', value: 'dev' }, { label: 'develop', value: 'develop' }
])
const projBranchLoading = ref(false)
async function fetchProjBranches() {
  if (!projForm.value.repo_url.trim()) return message.info('请先填写 Git 仓库地址后再拉取分支')
  projBranchLoading.value = true
  try {
    const r = await api.post('/git/branches', { repo_url: projForm.value.repo_url.trim(), token: projForm.value.git_token?.trim() || undefined })
    const opts = branchOptionsFrom(r)
    const list: string[] = opts.map(o => o.value)
    if (list.length) {
      projBranchOptions.value = opts
      if (!list.includes(projForm.value.default_branch)) projForm.value.default_branch = list.includes('main') ? 'main' : list[0]
      message.success(`从仓库拉到 ${list.length} 个分支，可下拉选择`)
    } else message.warning('仓库里未发现分支（空仓库），可手动输入分支名')
  } catch (e) { message.warning(errMsg(e)) } finally { projBranchLoading.value = false }
}
async function autoFetchProjBranches() {
  if (!projForm.value.repo_url.trim()) return
  try {
    const r = await api.post('/git/branches', { repo_url: projForm.value.repo_url.trim(), token: projForm.value.git_token?.trim() || undefined })
    const opts = branchOptionsFrom(r)
    const list: string[] = opts.map(o => o.value)
    if (list.length) {
      projBranchOptions.value = opts
      if (!list.includes(projForm.value.default_branch)) projForm.value.default_branch = list.includes('main') ? 'main' : list[0]
    }
  } catch { /* silent on blur */ }
}
function openProjectModal(pr?: any) {
  editProjId.value = pr?.id || null
  projGoFlow.value = true
  if (pr) {
    projForm.value = { name: pr.name, note: pr.note || '', codeMode: pr.repo_url ? 'git' : 'local', repo_url: pr.repo_url || '', local_dir: pr.local_dir || '', default_branch: pr.default_branch || 'main', git_token: '', checkout_mode: pr.checkout_mode === 'node' ? 'node' : 'server' }
    editProjHasToken.value = !!pr.git_cred_id
  } else {
    projForm.value = { name: '', note: '', codeMode: 'git', repo_url: '', local_dir: '', default_branch: 'main', git_token: '', checkout_mode: 'server' }
    editProjHasToken.value = false
  }
  projBranchOptions.value = [{ label: projForm.value.default_branch, value: projForm.value.default_branch }, { label: 'main', value: 'main' }]
  if (pr && projForm.value.codeMode === 'git' && projForm.value.repo_url) autoFetchProjBranches()
  showProjModal.value = true
}
async function saveProjectModal() {
  if (!projForm.value.name.trim()) return message.warning('请填写项目名称')
  projSaving.value = true
  try {
    const body = {
      name: projForm.value.name.trim(),
      note: projForm.value.note.trim(),
      repo_url: projForm.value.codeMode === 'git' ? projForm.value.repo_url.trim() : '',
      local_dir: projForm.value.codeMode === 'local' ? projForm.value.local_dir.trim() : '',
      default_branch: projForm.value.default_branch.trim() || 'main',
      git_token: projForm.value.git_token?.trim() || undefined,
      checkout_mode: projForm.value.codeMode === 'git' ? projForm.value.checkout_mode : 'server',
    }
    if (editProjId.value) {
      await api.put(`/projects/${editProjId.value}`, body)
      message.success('项目已更新')
      showProjModal.value = false
      load()
    } else {
      const r = await api.post('/projects', body)
      message.success(`项目「${body.name}」已创建`)
      showProjModal.value = false
      await load()
      let synced = 0
      if (syncRepoWf.value && (body.repo_url || body.local_dir)) {
        try {
          const s = await api.post(`/projects/${r.id}/sync-workflows`, { branch: body.default_branch })
          synced = s.count || 0
          if (synced) message.success(`已自动同步 ${synced} 条仓库工作流（仓库 YAML 驱动）`)
        } catch (e: any) { message.warning(`仓库工作流同步失败：${errMsg(e)}`) }
      }
      if (synced) router.replace({ query: { project: r.id } })
      else if (projGoFlow.value) router.push(`/flow-editor?new=1&project_id=${r.id}`)
      else router.replace({ query: { project: r.id } })
    }
  } catch (e) { message.error(errMsg(e)) } finally { projSaving.value = false }
}

const showProjQuick = ref(false)
const quickProjId = ref<string | null>(null)
const quickProj = ref({ name: '', note: '' })
const quickProjSaving = ref(false)
function openProjQuick(pr: any) {
  quickProjId.value = pr.id
  quickProj.value = { name: pr.name || '', note: pr.note || '' }
  showProjQuick.value = true
}
async function saveProjQuick() {
  const name = quickProj.value.name.trim()
  if (!name) return message.warning('请填写项目名称')
  const pr = projects.value.find((p: any) => p.id === quickProjId.value)
  if (!pr) return
  quickProjSaving.value = true
  try {
    await api.put(`/projects/${pr.id}`, {
      name,
      note: quickProj.value.note.trim(),
      repo_url: pr.repo_url || '',
      local_dir: pr.local_dir || '',
      default_branch: pr.default_branch || 'main'
    })
    message.success('项目名称与备注已更新')
    showProjQuick.value = false
    load()
  } catch (e) { message.error(errMsg(e)) } finally { quickProjSaving.value = false }
}

function openNewInProject(pr: any) { router.push(`/flow-editor?new=1&project_id=${pr.id}`) }
const runningAll = ref(false)
async function runAllProjectWorkflows(pr: any) {
  const list = pipelines.value.filter((p: any) => p.project_id === pr.id && p.enabled !== false)
  if (!list.length) return message.warning('该项目下没有已启用的工作流')
  if (!await confirmDialog(dialog, { title: '执行全部工作流', content: `将按默认分支「${pr.default_branch || 'main'}」依次触发项目「${pr.name}」下 ${list.length} 条已启用工作流，确认继续？`, positiveText: `执行 ${list.length} 条`, negativeText: '取消' })) return
  runningAll.value = true
  const fail: string[] = []
  let ok = 0
  for (const p of list) {
    try {
      await api.post(`/pipelines/${p.id}/run`, { branch: pr.default_branch || 'main', params: {} })
      ok++
    } catch (e) { fail.push(`${p.name}：${errMsg(e)}`) }
  }
  runningAll.value = false
  if (ok) message.success(`已触发 ${ok} 条工作流构建`)
  if (fail.length) message.warning(`有 ${fail.length} 条触发失败：${fail.join('；')}`)
  load(true)
}

async function syncProjectWorkflows(pr: any) {
  syncing.value = true
  try {
    const r = await api.post(`/projects/${pr.id}/sync-workflows`, { branch: pr.default_branch })
    message.success(r.count ? `已同步 ${r.count} 条仓库工作流` : '仓库中未发现新的工作流 YAML')
    load()
  } catch (e) { message.error(errMsg(e)) } finally { syncing.value = false }
}
async function confirmDeleteProject(pr: any) {
  const cnt = pipelines.value.filter((p: any) => p.project_id === pr.id).length
  if (!await confirmDialog(dialog, {
    title: '删除项目',
    content: `确认删除项目「${pr.name}」？将同时删除该项目下的 ${cnt} 条流水线、构建历史记录、部署记录、环境和项目专属用例/凭据。服务器上的 Git 仓库文件不会被删除。此操作不可撤销。`,
    positiveText: '确认删除项目', negativeText: '取消'
  })) return
  try {
    await api.del(`/projects/${pr.id}`)
    message.success(`项目「${pr.name}」已删除`)
    router.replace({ query: {} })
    load()
  } catch (e: any) { if (e?.response || e?.message) message.error(errMsg(e)) }
}
async function delPipeline(p: any) {
  if (!await confirmDialog(dialog, {
    title: '删除流水线',
    content: `确认删除流水线「${p.name}」？工作流配置将被移除（历史构建记录保留），此操作不可撤销。`,
    positiveText: '确认删除', negativeText: '取消'
  })) return
  try {
    await api.del(`/pipelines/${p.id}`)
    message.success('已删除')
    if (route.query.workflow === p.id) router.replace({ query: { project: p.project_id } })
    load()
  } catch (e: any) { if (e?.response || e?.message) message.error(errMsg(e)) }
}
function clonePipeline(p: any) { router.push(`/flow-editor?clone=${p.id}`) }
function onWfMore(key: string, pl: any) {
  if (key === 'sched') router.push('/scheduler')
  else if (key === 'clone') clonePipeline(pl)
  else if (key === 'del') delPipeline(pl)
}

// 手动触发弹窗（复用统一组件 RunWorkflowModal）
const showRun = ref(false)
const runTarget = ref<any>(null)
const runBranch = ref('main')
const runPrefillParams = ref<Record<string, string> | undefined>(undefined)
async function openRun(p: any, prefillBranch?: string, prefillParams?: Record<string, string>) {
  runTarget.value = p
  runBranch.value = prefillBranch || projects.value.find((x: any) => x.id === p.project_id)?.default_branch || 'main'
  runPrefillParams.value = prefillParams
  showRun.value = true
}
async function rerunBuild(p: any, b: any) {
  try {
    const d = await api.get(`/builds/${b.id}`)
    await openRun(p, d.build.branch, d.build.params || {})
  } catch (e) { message.error(errMsg(e)) }
}
</script>

<template>
  <div class="pipe-shell">
    <div v-if="!projects.length" class="pipe-empty-wrap">
      <n-empty description="还没有项目，先创建一个项目再添加工作流">
        <template #extra><n-button type="primary" @click="openProjectModal()">新建项目</n-button></template>
      </n-empty>
    </div>

    <template v-else>
      <!-- 全高贴边左侧项目树 -->
      <aside v-if="treeCollapsed" class="tree-collapsed-bar">
        <button type="button" class="tree-icon-btn" @click="treeCollapsed = false" title="展开项目树">
          <PanelLeftOpen :size="15" :stroke-width="1.8" />
        </button>
      </aside>
      <aside v-else class="tree-panel">
        <div class="tree-hd">
          <div class="tree-hd-top">
            <div class="tree-hd-title">
              <b>项目树</b>
              <span class="tree-meta kf-num">{{ projects.length }} 项目 · {{ pipelines.length }} 流程</span>
            </div>
            <div class="tree-hd-acts">
              <button type="button" class="tree-icon-btn" :class="{ spinning: refreshing }" :title="loadError ? '更新失败，点击重试' : (updatedText || '刷新')" @click="refreshNow">
                <RefreshCw :size="13.5" :stroke-width="1.8" />
              </button>
              <button type="button" class="tree-icon-btn" title="收起项目树" @click="treeCollapsed = true">
                <PanelLeftClose :size="14" :stroke-width="1.8" />
              </button>
            </div>
          </div>
          <n-input ref="searchRef" v-model:value="treeKw" clearable placeholder="搜索项目或工作流 (/)" size="small"
            @keydown.esc="treeKw = ''" @keydown.enter="onSearchEnter">
            <template #prefix><Search :size="13" style="color:var(--kf-muted)" /></template>
          </n-input>
        </div>

        <div class="tree-list" @contextmenu.self.prevent="showCtx($event, 'blank')">
          <div v-for="(g, gi) in treeProjects" :key="g.project.id" class="p-node" :class="{ spaced: gi > 0 }">
            <div class="p-row" :class="{ active: selection.kind === 'project' && selection.id === g.project.id }"
              tabindex="0" role="button" @click="selectProject(g.project.id)" @keydown.enter="selectProject(g.project.id)"
              @keydown.space.prevent="selectProject(g.project.id)" @contextmenu="showCtx($event, 'project', g.project)">
              <span class="pg-arrow" @click.stop="toggleCollapse(g.project.id)">
                <ChevronRight v-if="isCollapsed(g.project.id)" :size="13" />
                <ChevronDown v-else :size="13" />
              </span>
              <FolderGit2 :size="14" :stroke-width="1.75" class="tree-ico proj-ico" />
              <span class="p-name"><template v-for="(part, i) in hlParts(g.project.name)" :key="i"><mark v-if="part.hit" class="hl">{{ part.t }}</mark><template v-else>{{ part.t }}</template></template></span>
              <span class="p-count kf-num">{{ g.pipelines.length }}</span>
              <span class="row-actions">
                <button type="button" class="row-act" title="新建工作流" @click.stop="openNewInProject(g.project)"><Plus :size="13" /></button>
                <button type="button" class="row-act" title="更多操作" @click="openCtxAt($event, 'project', g.project)"><MoreHorizontal :size="13" /></button>
              </span>
            </div>
            <div v-if="!isCollapsed(g.project.id)" class="w-list">
              <template v-for="pl in g.pipelines" :key="pl.id">
                <div class="w-row"
                  :class="{ active: selection.kind === 'workflow' && selection.id === pl.id }"
                  tabindex="0" role="button" @click="selectWorkflow(pl.id, g.project.id)"
                  @keydown.enter="selectWorkflow(pl.id, g.project.id)" @keydown.space.prevent="selectWorkflow(pl.id, g.project.id)"
                  @contextmenu="showCtx($event, 'workflow', pl)">
                  <span class="wf-arrow" @click.stop="workflowJobs(pl).length > 1 && toggleWfCollapse(pl.id)">
                    <template v-if="workflowJobs(pl).length > 1">
                      <ChevronRight v-if="isWfCollapsed(pl.id)" :size="12" />
                      <ChevronDown v-else :size="12" />
                    </template>
                  </span>
                  <Workflow :size="13" :stroke-width="1.75" class="tree-ico wf-ico" />
                  <span class="w-title" :title="pl.name"><template v-for="(part, i) in hlParts(pl.name)" :key="i"><mark v-if="part.hit" class="hl">{{ part.t }}</mark><template v-else>{{ part.t }}</template></template></span>
                  <span v-if="workflowJobs(pl).length > 1" class="ex-badge kf-num">{{ workflowJobs(pl).length }}</span>
                  <span v-else-if="pl.target_kind && pl.target_kind !== 'local'" class="ex-badge">{{ pl.target_kind === 'docker' ? 'DK' : pl.target_kind === 'agent' ? 'AG' : 'SSH' }}</span>
                  <span class="dot wf-dot" :class="statusDot(pl.id)"></span>
                  <span class="row-actions">
                    <button type="button" class="row-act" title="手动触发" @click.stop="openRun(pl)"><Play :size="11.5" /></button>
                    <button type="button" class="row-act" title="更多操作" @click="openCtxAt($event, 'workflow', pl)"><MoreHorizontal :size="13" /></button>
                  </span>
                </div>
                <div v-if="workflowJobs(pl).length > 1 && !isWfCollapsed(pl.id)" class="job-list">
                  <div v-for="j in workflowJobs(pl)" :key="j.key" class="job-row" tabindex="0" role="button"
                    @click="openJob(pl, j, g.project.id)" @keydown.enter="openJob(pl, j, g.project.id)" @contextmenu="showCtx($event, 'workflow', pl)">
                    <span class="dot job-dot" :class="jobDot(jobStatus(pl, j))"></span>
                    <span class="job-title">{{ j.name }}</span>
                    <span v-if="jobTargetShort(j)" class="ex-badge subtle">{{ jobTargetShort(j) }}</span>
                  </div>
                </div>
              </template>
              <button v-if="!g.pipelines.length" type="button" class="empty-add-row" @click="openNewInProject(g.project)">
                <Plus :size="12" />
                <span>添加工作流</span>
              </button>
            </div>
          </div>
          <div v-if="!treeProjects.length" class="kf-muted" style="padding:18px;text-align:center">无匹配项目或工作流</div>
        </div>

        <div class="tree-foot">
          <button type="button" class="tree-new-proj" @click="openProjectModal()">
            <Plus :size="14" />
            <span>新建项目</span>
          </button>
        </div>
      </aside>

      <!-- 右侧详情（独立滚动） -->
      <section class="detail-panel">
        <!-- 项目详情（Tab 拆分避免堆叠） -->
        <template v-if="!selectedWorkflow && selectedProject">
          <div class="d-head">
            <div>
              <h1 class="d-title">{{ selectedProject.name }}
                <n-tag v-if="selectedProject.git_cred_id" size="tiny" :bordered="false" type="success">私有仓库凭据</n-tag>
              </h1>
              <div class="d-sub">
                <span>项目 · {{ pipelines.filter((p: any) => p.project_id === selectedProject.id).length }} 条工作流</span>
                <span>·</span>
                <span class="kf-mono">{{ selectedProject.repo_url || selectedProject.local_dir || '未配置源码' }}</span>
                <span>·</span>
                <span class="kf-mono">@ {{ selectedProject.default_branch }}</span>
              </div>
              <div v-if="selectedProject.note" class="proj-note"><span class="proj-note-label">备注</span><span>{{ selectedProject.note }}</span></div>
            </div>
            <div class="kf-flex" style="gap:8px">
              <n-button size="small" type="primary" :loading="runningAll" @click="runAllProjectWorkflows(selectedProject)">
                <template #icon><Play :size="12" /></template>
                执行全部
              </n-button>
              <n-button size="small" @click="openNewInProject(selectedProject)">新建工作流</n-button>
              <n-dropdown trigger="click" :options="[{ label: '同步仓库工作流', key: 'sync' }, { label: '编辑项目', key: 'edit' }]" @select="(k: string) => k === 'sync' ? syncProjectWorkflows(selectedProject) : openProjectModal(selectedProject)">
                <n-button size="small">更多 ▾</n-button>
              </n-dropdown>
            </div>
          </div>

          <n-tabs v-model:value="projTab" type="line" size="small" style="margin-bottom:14px">
            <n-tab name="overview">概览与工作流</n-tab>
            <n-tab name="runs">运行记录</n-tab>
            <n-tab name="settings">仓库与环境</n-tab>
          </n-tabs>

          <template v-if="projTab === 'overview'">
            <div class="kpi-grid">
              <div class="kf-kpi-card clickable" @click="projTab = 'runs'"><div class="kpi-lb">累计构建</div><div class="kpi-vl">{{ projectStats(selectedProject).total }}</div><div class="kpi-ft">成功 {{ projectStats(selectedProject).succ }} · 失败 {{ projectStats(selectedProject).total - projectStats(selectedProject).succ }}</div></div>
              <div class="kf-kpi-card"><div class="kpi-lb">构建成功率</div><div class="kpi-vl" :style="{ color: (projectStats(selectedProject).rate ?? 0) >= 80 ? 'var(--kf-success-ink)' : 'var(--kf-warn-ink)' }">{{ projectStats(selectedProject).rate === null ? '—' : projectStats(selectedProject).rate + '%' }}</div><div class="kpi-ft">仅统计已结束构建</div></div>
              <div class="kf-kpi-card clickable" @click="openBuild(projectStats(selectedProject).last?.id)"><div class="kpi-lb">最近一次构建</div><div class="kpi-vl" style="font-size:16px;padding-top:4px">{{ projectStats(selectedProject).last ? `${durationText(projectStats(selectedProject).last)} · ${buildStatusMap[projectStats(selectedProject).last.status]?.label || projectStats(selectedProject).last.status}` : '—' }}</div><div class="kpi-ft">{{ projectStats(selectedProject).last ? '#' + projectStats(selectedProject).last.id.slice(0, 8) : '尚未触发' }}</div></div>
              <div class="kf-kpi-card clickable" @click="projTab = 'settings'"><div class="kpi-lb">部署环境</div><div class="kpi-vl">{{ envsOf(selectedProject.id).length }}</div><div class="kpi-ft">{{ envsOf(selectedProject.id).map((e: any) => e.name).join(' / ') || '未配置' }}</div></div>
            </div>

            <n-card size="small" class="d-card">
              <template #header><div class="kf-flex" style="justify-content:space-between;width:100%"><b>项目工作流</b><n-button size="tiny" text type="primary" @click="router.push('/scheduler')">调度中心 →</n-button></div></template>
              <n-table :bordered="false" :single-line="false" size="small">
                <thead><tr><th>工作流</th><th>启用</th><th>执行位置</th><th>最近状态</th><th style="text-align:right">操作</th></tr></thead>
                <tbody>
                  <tr v-for="pl in pipelines.filter((p: any) => p.project_id === selectedProject.id)" :key="pl.id">
                    <td><span class="link" tabindex="0" role="button" @click="selectWorkflow(pl.id, selectedProject.id)" @keydown.enter="selectWorkflow(pl.id, selectedProject.id)">{{ pl.name }}</span> <n-tag v-if="pl.repo_workflow_path" size="tiny" :bordered="false" type="warning">仓库 YAML</n-tag></td>
                    <td><span class="kf-flex" style="gap:6px"><n-switch :value="pl.enabled" :loading="toggling.includes(pl.id)" size="small" @update:value="(v: boolean) => toggleEnabled(pl, v)" /><span class="kf-muted">{{ pl.enabled ? '已启用' : '已停用' }}</span></span></td>
                    <td><span class="kf-muted">{{ pl.target_kind === 'local' ? '本机' : pl.target_kind === 'docker' ? 'Docker' : pl.target_kind === 'ssh' ? 'SSH 服务器' : pl.target_kind === 'agent' ? '探针' : '异机' }}</span></td>
                    <td><span class="dot" :class="statusDot(pl.id)" style="display:inline-block;margin-right:6px"></span>{{ buildStatusMap[pipelineBuilds(pl.id)[0]?.status]?.label || '未运行' }}</td>
                    <td style="text-align:right">
                      <div class="kf-flex" style="justify-content:flex-end;gap:10px">
                        <n-button size="tiny" text type="primary" :disabled="!pl.enabled" @click="openRun(pl)">运行</n-button>
                        <n-button size="tiny" text type="primary" @click="openFlowEditor(pl.id)">编排</n-button>
                        <n-button size="tiny" text type="primary" @click="selectWorkflow(pl.id, selectedProject.id)">详情</n-button>
                      </div>
                    </td>
                  </tr>
                  <tr v-if="!pipelines.some((p: any) => p.project_id === selectedProject.id)"><td colspan="5" class="kf-muted">该项目还没有工作流，<n-button size="tiny" text type="primary" @click="openNewInProject(selectedProject)">+ 新建工作流</n-button></td></tr>
                </tbody>
              </n-table>
            </n-card>
          </template>

          <template v-else-if="projTab === 'runs'">
            <n-card size="small" class="d-card">
              <template #header><div class="kf-flex" style="justify-content:space-between;width:100%"><b>工作流运行（总体链路）</b><n-button size="tiny" text type="primary" @click="router.push('/builds')">全部构建记录 →</n-button></div></template>
              <div v-if="projectRuns(selectedProject.id).length" class="run-list">
                <div v-for="(r, ri) in projectRuns(selectedProject.id)" :key="r.id" class="run-block">
                  <div class="run-row" @click="router.push('/runs/' + r.id)">
                    <n-tag size="tiny" :bordered="false" :type="buildStatusMap[r.status]?.type || 'info'">{{ buildStatusMap[r.status]?.label || r.status }}</n-tag>
                    <span class="kf-mono hist-id" :title="r.id">#{{ r.id.slice(0, 8) }}</span>
                    <span class="run-wf">{{ r.pipeline_name }}</span>
                    <span class="kf-muted">{{ r.branch || '-' }}</span>
                    <span class="kf-muted kf-num">{{ runDurationText(r) }}</span>
                    <span class="kf-muted kf-mono">{{ toLocal(r.created_at) }}</span>
                    <span style="flex:1"></span>
                    <n-button size="tiny" text @click.stop="toggleRunPlan(r, ri)">{{ isRunPlanOpen(r, ri) ? '收起编排' : '展开编排' }}</n-button>
                    <n-button size="tiny" text type="primary" @click.stop="router.push('/runs/' + r.id)">链路 →</n-button>
                  </div>
                  <div v-if="isRunPlanOpen(r, ri)" class="run-plan">
                    <div class="plan-node">开始</div>
                    <div class="plan-arrow">→</div>
                    <div class="plan-jobs">
                      <div v-for="j in r.jobs" :key="j.id" class="plan-job" :class="'st-' + j.status" @click="router.push('/runs/' + r.id + '?job=' + j.id)">
                        <div class="plan-job-head">
                          <b>{{ j.job_name || j.job_key || 'job' }}</b>
                          <n-tag size="tiny" :bordered="false" :type="buildStatusMap[j.status]?.type || 'info'">{{ buildStatusMap[j.status]?.label || j.status }}</n-tag>
                        </div>
                        <div class="kf-muted" style="font-size:11px">{{ durationText(j) }}
                          <span v-for="s in (j.steps_state || [])" :key="s.index" class="plan-step" :class="'st-' + s.status">{{ s.name }}</span>
                        </div>
                      </div>
                    </div>
                    <div class="plan-arrow">→</div>
                    <div class="plan-node">结束</div>
                  </div>
                </div>
              </div>
              <div v-else class="kf-muted" style="padding:6px 0">还没有运行记录，点「执行全部」跑一次</div>
            </n-card>

            <n-card size="small" class="d-card">
              <template #header><div class="kf-flex" style="justify-content:space-between;width:100%"><b>最近构建记录（明细）</b><n-button size="tiny" text type="primary" @click="router.push('/builds')">全部构建记录 →</n-button></div></template>
              <n-table :bordered="false" :single-line="false" size="small">
                <thead><tr><th>状态</th><th>构建</th><th>工作流</th><th>分支</th><th>耗时</th><th>触发人</th><th>开始时间</th><th style="text-align:right">操作</th></tr></thead>
                <tbody>
                  <tr v-for="b in projectBuilds(selectedProject.id).slice(0, 12)" :key="b.id">
                    <td><n-tag size="tiny" :bordered="false" :type="buildStatusMap[b.status]?.type || 'info'">{{ buildStatusMap[b.status]?.label || b.status }}</n-tag></td>
                    <td><span class="link kf-mono" tabindex="0" role="button" @click="router.push('/builds?id=' + b.id)" @keydown.enter="router.push('/builds?id=' + b.id)">#{{ b.id.slice(0, 8) }}</span></td>
                    <td><span class="link" tabindex="0" role="button" @click="selectWorkflow(b.pipeline_id, selectedProject.id)" @keydown.enter="selectWorkflow(b.pipeline_id, selectedProject.id)">{{ pipelines.find((p: any) => p.id === b.pipeline_id)?.name || b.pipeline_name || '已删除的流水线' }}</span></td>
                    <td>{{ b.branch || '-' }}</td><td class="kf-num">{{ durationText(b) }}</td><td class="kf-muted">{{ b.trigger_by }}</td>
                    <td class="kf-muted kf-mono" :title="timeAgo(b.started_at)">{{ toLocal(b.started_at) }}</td>
                    <td style="text-align:right"><span class="row-ops"><n-button size="tiny" text type="primary" @click="router.push('/builds?id=' + b.id)">日志</n-button><n-button size="tiny" text @click="rerunBuild(pipelines.find((p: any) => p.id === b.pipeline_id) || { id: b.pipeline_id, project_id: selectedProject.id }, b)">重跑</n-button></span></td>
                  </tr>
                  <tr v-if="!projectBuilds(selectedProject.id).length"><td colspan="8" class="kf-muted">暂无构建记录</td></tr>
                </tbody>
              </n-table>
            </n-card>
          </template>

          <template v-else>
            <div class="two-col">
              <n-card size="small" class="d-card">
                <template #header><b>仓库与配置</b></template>
                <div class="kv">
                  <div class="k">仓库地址</div><div class="v kf-mono">{{ selectedProject.repo_url || selectedProject.local_dir || '—' }}</div>
                  <div class="k">默认分支</div><div class="v kf-mono">{{ selectedProject.default_branch }}</div>
                  <div class="k">拉取方式</div><div class="v">{{ selectedProject.checkout_mode === 'node' ? '节点层自行拉取' : '主服务端拉取并下发' }}</div>
                  <div class="k">Git 凭据</div><div class="v kf-muted">{{ selectedProject.git_cred_id ? '已配置加密凭据' : '未配置' }}</div>
                  <div class="k">创建时间</div><div class="v kf-muted kf-num">{{ toLocal(selectedProject.created_at) }}</div>
                </div>
              </n-card>
              <n-card size="small" class="d-card">
                <template #header><b>环境与健康检查</b></template>
                <div v-if="envsOf(selectedProject.id).length">
                  <div v-for="e in envsOf(selectedProject.id)" :key="e.id" class="env-kv-row">
                    <span><b>{{ e.name }}</b> <span class="kf-muted" style="font-size:11px">({{ e.env_type }})</span></span>
                    <span class="kf-muted kf-mono" style="font-size:11px">{{ e.config?.base_url || '未配置健康检查' }}</span>
                  </div>
                </div>
                <div v-else class="kf-muted">暂无部署环境，可在「部署与回滚」新建</div>
              </n-card>
            </div>
          </template>
        </template>

        <!-- 工作流详情 -->
        <template v-else-if="selectedWorkflow">
          <div class="d-head">
            <div>
              <h1 class="d-title">{{ selectedWorkflow.name }}
                <n-tag v-if="selectedWorkflow.repo_workflow_path" size="tiny" :bordered="false" type="warning">仓库 YAML</n-tag>
              </h1>
              <div class="d-sub">
                <span class="link" tabindex="0" role="button" @click="selectProject(selectedWorkflow.project_id)" @keydown.enter="selectProject(selectedWorkflow.project_id)">← {{ projects.find((p: any) => p.id === selectedWorkflow.project_id)?.name || '项目' }}</span>
                <span>·</span>
                <span class="inline-state"><span class="dot" :class="selectedWorkflow.enabled ? 'ok' : 'idle'"></span>{{ selectedWorkflow.enabled ? '已启用' : '已停用' }}</span>
                <span>·</span>
                <span>{{ selectedWorkflow.target_kind === 'local' ? '本机' : selectedWorkflow.target_kind === 'docker' ? 'Docker' : selectedWorkflow.target_kind === 'ssh' ? 'SSH 服务器' : selectedWorkflow.target_kind === 'agent' ? '探针' : '异机' }}</span>
                <span>·</span>
                <span>最近 {{ buildStatusMap[workflowStats(selectedWorkflow).last?.status]?.label || '无' }}</span>
                <span>·</span>
                <span class="kf-num">成功率 {{ workflowStats(selectedWorkflow).rate === null ? '—' : workflowStats(selectedWorkflow).rate + '%' }}</span>
                <n-tag v-if="selectedWorkflow.concurrency_mode === 'cancel_previous'" size="tiny" :bordered="false" type="warning">取消旧运行</n-tag>
                <n-tag v-else-if="selectedWorkflow.concurrency_mode === 'queue_exclusive'" size="tiny" :bordered="false" type="info">互斥排队</n-tag>
                <n-tag v-for="cb in cronBadges(selectedWorkflow)" :key="cb" size="tiny" :bordered="false" type="warning">{{ cb }}</n-tag>
              </div>
            </div>
            <div class="kf-flex" style="gap:8px">
              <n-button size="small" type="primary" @click="openRun(selectedWorkflow)">
                <template #icon><Play :size="12" /></template>
                手动触发
              </n-button>
              <n-button size="small" @click="openFlowEditor(selectedWorkflow.id)">编辑画布</n-button>
              <n-dropdown trigger="click" :options="[{ label: '定时调度', key: 'sched' }, { label: '克隆工作流', key: 'clone' }, { type: 'divider', key: 'd1' }, { label: '删除工作流', key: 'del' }]" @select="(k: string) => onWfMore(k, selectedWorkflow)">
                <n-button size="small">更多 ▾</n-button>
              </n-dropdown>
            </div>
          </div>

          <n-tabs v-model:value="wfTab" type="line" size="small" style="margin-bottom:14px">
            <n-tab name="config">基础配置</n-tab>
            <n-tab name="overview">概览与编排</n-tab>
            <n-tab name="history">运行历史</n-tab>
          </n-tabs>

          <n-card v-if="wfTab === 'config'" size="small" class="d-card">
            <template #header><b>基础信息</b></template>
            <div class="kv">
              <div class="k">所属项目</div><div class="v"><span class="link" tabindex="0" role="button" @click="selectProject(selectedWorkflow.project_id)" @keydown.enter="selectProject(selectedWorkflow.project_id)">{{ projects.find((p: any) => p.id === selectedWorkflow.project_id)?.name }}</span> <span class="kf-muted kf-mono">{{ projects.find((p: any) => p.id === selectedWorkflow.project_id)?.repo_url || projects.find((p: any) => p.id === selectedWorkflow.project_id)?.local_dir }}</span></div>
              <div class="k">项目备注</div><div class="v" :class="{ 'kf-muted': !selectedProject?.note }" style="white-space:pre-wrap">{{ selectedProject?.note || '未填写' }}</div>
              <div class="k">触发方式</div>
              <div class="v">
                {{ selectedWorkflow.trigger_kind === 'webhook' ? 'Webhook' : selectedWorkflow.trigger_kind === 'both' ? '手动 + Webhook' : selectedWorkflow.trigger_kind === 'cron' ? 'Cron 定时' : '手动触发' }}
                <n-tag v-if="selectedWorkflow.webhook_branches" size="tiny" :bordered="false" type="info" class="kf-mono">{{ selectedWorkflow.webhook_branches }}</n-tag>
                <n-tag v-for="cb in cronBadges(selectedWorkflow)" :key="cb" size="tiny" :bordered="false" type="warning">{{ cb }}</n-tag>
              </div>
              <div class="k">工具链版本</div><div class="v">{{ Object.entries(selectedWorkflow.toolchain || {}).filter(([, v]) => v).map(([k, v]) => `${k.toUpperCase()} ${v}`).join(' · ') || '不限' }}</div>
              <div class="k">审批人</div><div class="v">{{ approvalLabel(selectedWorkflow) }}</div>
              <div class="k">工作流定义</div><div class="v kf-mono">{{ selectedWorkflow.repo_workflow_path || '平台画布 / YAML（可在编辑器切换）' }}</div>
              <div class="k">环境变量</div>
              <div class="v">
                <div v-if="wfEnvEntries.length" class="cfg-env-list">
                  <div v-for="[ek, ev] in wfEnvEntries" :key="ek" class="cfg-env-row">
                    <span class="kf-mono cfg-env-key">{{ ek }}</span>
                    <span class="cfg-env-val" :class="{ secret: String(ev ?? '').startsWith('cred:') }">{{ wfEnvDisplay(ev) }}</span>
                  </div>
                </div>
                <span v-else class="kf-muted">未配置环境变量</span>
              </div>
              <div class="k">触发参数</div>
              <div class="v">
                <div v-if="wfConfigLoading" class="kf-muted">正在加载触发参数…</div>
                <div v-else-if="wfInputs.length" class="cfg-param-list">
                  <div v-for="inp in wfInputs" :key="inp.key" class="cfg-param-row">
                    <div class="cfg-param-head">
                      <b>{{ inp.label || inp.key }}</b>
                      <span class="kf-mono cfg-param-key">{{ inp.key }}</span>
                      <n-tag size="tiny" :bordered="false">{{ wfParamType(inp.type) }}</n-tag>
                      <n-tag v-if="inp.required" size="tiny" :bordered="false" type="warning">必填</n-tag>
                    </div>
                    <div class="cfg-param-meta">
                      <span>默认值：<b>{{ wfParamDefault(inp) }}</b></span>
                      <span v-if="inp.type === 'choice' && (inp.options || []).length">选项：{{ (inp.options || []).join(' / ') }}</span>
                      <span v-if="inp.help">{{ inp.help }}</span>
                    </div>
                  </div>
                </div>
                <span v-else class="kf-muted">未配置触发参数</span>
              </div>
            </div>
          </n-card>

          <!-- 免滚动竖排 Stage 编排预览 -->
          <n-card v-if="wfTab === 'overview'" size="small" class="d-card">
            <template #header><div class="kf-flex" style="justify-content:space-between;width:100%"><b>{{ workflowJobs(selectedWorkflow).length > 1 ? '编排拓扑（' + workflowJobs(selectedWorkflow).length + ' 个任务）' : '步骤编排（' + (selectedWorkflow.steps || []).length + ' 个节点）' }}</b><span class="kf-muted" style="font-size:11.5px">点击步骤直达画布编辑</span></div></template>
            <div v-if="workflowJobs(selectedWorkflow).length > 1" ref="topoWrapRef" class="st-graph-wrap">
              <svg class="st-svg" :width="topoSvg.w" :height="topoSvg.h" :viewBox="`0 0 ${topoSvg.w} ${topoSvg.h}`">
                <defs>
                  <marker id="st-arrow" viewBox="0 0 10 10" refX="8.5" refY="5" markerWidth="6" markerHeight="6" orient="auto-start-reverse">
                    <path d="M 0 1.5 L 10 5 L 0 8.5 z" style="fill: var(--kf-border-strong)" />
                  </marker>
                  <marker id="st-arrow-active" viewBox="0 0 10 10" refX="8.5" refY="5" markerWidth="6.5" markerHeight="6.5" orient="auto-start-reverse">
                    <path d="M 0 1.5 L 10 5 L 0 8.5 z" style="fill: var(--kf-primary)" />
                  </marker>
                </defs>
                <g v-for="e in topoEdges" :key="e.id">
                  <path v-if="e.active" :d="e.d" fill="none" style="stroke: var(--kf-primary-soft)" stroke-width="5.5" stroke-linecap="round" />
                  <path
                    :d="e.d"
                    fill="none"
                    :style="{ stroke: e.active ? 'var(--kf-primary)' : 'var(--kf-border-strong)' }"
                    :stroke-width="e.active ? 2 : 1.5"
                    :marker-end="e.active ? 'url(#st-arrow-active)' : 'url(#st-arrow)'"
                  />
                </g>
              </svg>
              <div class="st-graph">
                <div v-for="(stage, si) in previewStages(selectedWorkflow)" :key="si" class="st-col">
                  <div class="st-col-hd">
                    <span class="st-stage-pill" :class="{ parallel: stage.length > 1 }">
                      Stage {{ si + 1 }} · {{ stage.length > 1 ? `并行 ${stage.length}` : si === 0 ? '入口' : si === previewStages(selectedWorkflow).length - 1 ? '汇合' : '串行' }}
                    </span>
                  </div>
                  <div class="st-col-jobs">
                    <div
                      v-for="j in stage"
                      :key="j.key"
                      class="st-job"
                      :class="{ active: hoverTopoJob === j.key, related: relatedTopoKeys.has(j.key) }"
                      @mouseenter="hoverTopoJob = j.key"
                      @mouseleave="hoverTopoJob = ''"
                    >
                      <span v-if="si > 0" :data-st-in="j.key" class="st-port st-in" :class="{ active: hoverTopoJob === j.key || relatedTopoKeys.has(j.key) }" />
                      <span v-if="si < previewStages(selectedWorkflow).length - 1" :data-st-out="j.key" class="st-port st-out" :class="{ active: hoverTopoJob === j.key || relatedTopoKeys.has(j.key) }" />
                      <div class="st-job-hd">
                        <span class="st-job-name" :title="j.name">{{ j.name }}</span>
                        <span v-if="j.target && j.target !== 'local'" class="st-job-tgt">{{ jobTargetLabel(j) }}</span>
                      </div>
                      <div class="st-steps">
                        <div
                          v-for="(s, idx) in (j.steps || [])"
                          :key="idx"
                          class="st-step"
                          :style="{ '--st-accent': nodeGroupColor(s.kind) }"
                          :title="`${s.name} · ${stepSummary(s)}`"
                          @click="openFlowEditor(selectedWorkflow.id, s.id)"
                        >
                          <span class="st-step-idx kf-num">{{ Number(idx) + 1 }}</span>
                          <span class="st-step-name">{{ s.name }}</span>
                          <span class="st-step-kind">{{ NODE_KINDS[s.kind]?.label || s.kind }}</span>
                        </div>
                        <div v-if="!(j.steps || []).length" class="kf-muted" style="font-size:11px;padding:4px 6px">暂无步骤</div>
                      </div>
                    </div>
                  </div>
                </div>
              </div>
            </div>
            <div v-else class="flow-chain">
              <template v-for="(col, ci) in flowColumns(selectedWorkflow)" :key="ci">
                <div class="flow-step" :class="{ last: ci === flowColumns(selectedWorkflow).length - 1 }">
                <div class="fs-rail">
                  <span class="fs-dot kf-num" :style="{ '--fs-accent': col.length > 1 ? 'var(--kf-primary)' : nodeGroupColor(col[0]?.kind) }">{{ ci + 1 }}</span>
                  <span class="fs-line" />
                </div>
                <div class="flow-col" :class="{ parallel: col.length > 1 }">
                  <div v-if="col.length > 1" class="col-parallel-tag">并行 ×{{ col.length }}</div>
                  <div v-for="(s, si) in col" :key="si" class="flow-node clickable-step" @click="openFlowEditor(selectedWorkflow.id, s.id)">
                    <div class="fn-kind" :style="{ color: nodeGroupColor(s.kind) }">{{ NODE_KINDS[s.kind]?.label || s.kind }}<span v-if="s.if_expr" style="color:var(--kf-purple-ink)"> · if</span></div>
                    <div class="fn-name">{{ s.name }}</div>
                    <div class="fn-cmd kf-mono">{{ stepSummary(s) }}</div>
                  </div>
                </div>
                </div>
              </template>
              <span v-if="!flowColumns(selectedWorkflow).length" class="kf-muted">暂无步骤</span>
            </div>
          </n-card>

          <n-card v-if="wfTab === 'overview' || wfTab === 'history'" size="small" class="d-card">
            <template #header><div class="kf-flex" style="justify-content:space-between;width:100%"><b>{{ workflowJobs(selectedWorkflow).length > 1 ? '最近运行（每次含 ' + workflowJobs(selectedWorkflow).length + ' 个任务）' : '最近运行历史' }}</b><n-button size="tiny" text type="primary" @click="router.push('/builds')">全部构建记录 →</n-button></div></template>
            <template v-if="workflowJobs(selectedWorkflow).length > 1">
              <div v-if="workflowRuns(selectedWorkflow).length">
                <div v-for="r in workflowRuns(selectedWorkflow)" :key="r.id" class="wf-run-row" @click="router.push('/runs/' + r.id)">
                  <n-tag size="tiny" :bordered="false" :type="buildStatusMap[r.status]?.type || 'info'">{{ buildStatusMap[r.status]?.label || r.status }}</n-tag>
                  <span class="kf-mono hist-id">#{{ r.id.slice(0, 8) }}</span>
                  <span class="wf-run-jobs">
                    <span v-for="j in r.jobs" :key="j.id" class="job-pill" :class="'st-' + j.status" :title="`${j.job_name || j.job_key} · ${buildStatusMap[j.status]?.label || j.status}`">
                      <span class="dot" :class="jobDot(j.status)"></span>
                      <span>{{ j.job_name || j.job_key }}</span>
                    </span>
                  </span>
                  <span class="kf-muted">{{ r.branch || '-' }}</span>
                  <span class="kf-muted kf-num">{{ runDurationText(r) }}</span>
                  <span class="kf-muted kf-mono">{{ toLocal(r.created_at) }}</span>
                  <n-button size="tiny" text type="primary" @click.stop="router.push('/runs/' + r.id)">查看链路</n-button>
                </div>
              </div>
              <div v-else class="kf-muted" style="padding:6px 0">尚未产生运行记录</div>
            </template>
            <template v-else>
              <div v-if="recentBuilds(selectedWorkflow.id).length" class="hist-list">
                <div class="hist-row hist-head">
                  <span>状态</span><span>构建</span><span>分支</span><span>耗时</span><span>触发人</span><span>开始时间</span><span></span><span></span>
                </div>
                <div v-for="b in recentBuilds(selectedWorkflow.id)" :key="b.id" class="hist-row">
                  <n-tag size="tiny" :bordered="false" :type="buildStatusMap[b.status]?.type || 'info'">{{ buildStatusMap[b.status]?.label || b.status }}</n-tag>
                  <span class="kf-mono hist-id" tabindex="0" role="button" @click="router.push('/builds?id=' + b.id)" @keydown.enter="router.push('/builds?id=' + b.id)">#{{ b.id.slice(0, 8) }}</span>
                  <span class="hist-branch">{{ b.branch || '-' }}</span>
                  <span class="kf-muted kf-num">{{ durationText(b) }}</span>
                  <span class="kf-muted hist-trigger">{{ b.trigger_by }}</span>
                  <span class="kf-muted kf-mono" :title="timeAgo(b.started_at)">{{ toLocal(b.started_at) }}</span>
                  <n-button size="tiny" text type="primary" @click="router.push('/builds?id=' + b.id)">日志</n-button>
                  <n-button size="tiny" text @click="rerunBuild(selectedWorkflow, b)">重跑</n-button>
                </div>
              </div>
              <div v-else class="kf-muted" style="padding:6px 0">尚未产生打包记录，点击「手动触发」跑第一次</div>
            </template>
          </n-card>
        </template>

        <n-empty v-else description="从左侧项目树选择一个项目或工作流" style="margin:80px 0" />
      </section>
    </template>

    <KfContextMenu :show="ctx.show" :x="ctx.x" :y="ctx.y" :items="ctx.items" @select="onCtxSelect" />

    <n-modal v-model:show="showProjModal" style="width:540px">
      <n-card :title="editProjId ? '编辑项目' : '新建项目'" :bordered="false" size="small">
        <n-form label-width="100" size="small">
          <n-form-item label="项目名称"><n-input v-model:value="projForm.name" placeholder="例如：订单中心服务" /></n-form-item>
          <n-form-item label="项目备注">
            <n-input v-model:value="projForm.note" type="textarea" :autosize="{ minRows: 2, maxRows: 4 }"
              placeholder="可选，记录项目用途、负责人或注意事项" show-count :maxlength="500" />
          </n-form-item>
          <n-form-item label="源码方式">
            <n-radio-group v-model:value="projForm.codeMode">
              <n-radio value="git">Git 仓库</n-radio><n-radio value="local">服务器本地目录</n-radio>
            </n-radio-group>
          </n-form-item>
          <n-form-item v-if="projForm.codeMode === 'git'" label="Git 仓库地址">
            <n-input v-model:value="projForm.repo_url" placeholder="https://... 或服务器上的 /home/.../xxx.git" class="kf-mono" @blur="autoFetchProjBranches" @keyup.enter="fetchProjBranches" />
          </n-form-item>
          <n-form-item v-else label="本地目录">
            <n-input v-model:value="projForm.local_dir" placeholder="/home/laycoding/my-project" class="kf-mono" />
          </n-form-item>
          <n-form-item v-if="projForm.codeMode === 'git'" label="源码拉取方式">
            <div style="width:100%">
              <n-radio-group v-model:value="projForm.checkout_mode">
                <n-radio value="server">主服务端拉取并下发（推荐）</n-radio>
                <n-radio value="node">节点层自行拉取</n-radio>
              </n-radio-group>
              <div class="kf-muted" style="margin-top:4px">
                服务端模式每次运行只拉一次代码并统一打包下发，版本一致且凭据不出控制面；超大仓库或控制面连不到私有 Git 时可切为节点自拉。
              </div>
            </div>
          </n-form-item>
          <n-form-item v-if="projForm.codeMode === 'git'" label="私有仓库令牌">
            <div style="width:100%">
              <n-input v-model:value="projForm.git_token" type="password" show-password-on="click"
                :placeholder="editProjId && editProjHasToken ? '已配置加密令牌，留空保持不变' : '私有仓库填 GitHub Token / PAT（repo 只读权限）；公开仓库留空'"
                autocomplete="off" />
              <div class="kf-muted" style="margin-top:4px">加密存入凭据库，只写不回显；拉取分支与 git clone 自动携带，日志中自动脱敏。</div>
            </div>
          </n-form-item>
          <n-form-item label="默认分支">
            <div class="kf-flex" style="width:100%">
              <n-select v-model:value="projForm.default_branch" :options="projBranchOptions" filterable tag
                :loading="projBranchLoading" placeholder="下拉选择或输入分支" style="flex:1" />
              <n-button size="small" secondary type="primary" :loading="projBranchLoading" @click="fetchProjBranches">拉取分支</n-button>
            </div>
          </n-form-item>
        </n-form>
        <template #footer>
          <div class="kf-flex" style="justify-content:space-between;width:100%">
            <div v-if="!editProjId" class="kf-flex" style="gap:12px">
              <n-checkbox v-model:checked="syncRepoWf">自动同步仓库工作流</n-checkbox>
              <n-checkbox v-model:checked="projGoFlow">创建后新建第一条工作流</n-checkbox>
            </div>
            <span v-else></span>
            <div class="kf-flex">
              <n-button size="small" @click="showProjModal = false">取消</n-button>
              <n-button size="small" type="primary" :loading="projSaving" @click="saveProjectModal">保存项目</n-button>
            </div>
          </div>
        </template>
      </n-card>
    </n-modal>

    <n-modal v-model:show="showProjQuick" style="width:440px">
      <n-card title="编辑项目名称与备注" :bordered="false" size="small">
        <n-form label-width="80" size="small">
          <n-form-item label="项目名称"><n-input v-model:value="quickProj.name" placeholder="请输入项目名称" show-count :maxlength="128" /></n-form-item>
          <n-form-item label="项目备注">
            <n-input v-model:value="quickProj.note" type="textarea" :autosize="{ minRows: 3, maxRows: 6 }"
              placeholder="可选，记录项目用途、负责人或注意事项" show-count :maxlength="500" />
          </n-form-item>
        </n-form>
        <template #footer>
          <div class="kf-flex" style="justify-content:flex-end">
            <n-button size="small" @click="showProjQuick = false">取消</n-button>
            <n-button size="small" type="primary" :loading="quickProjSaving" @click="saveProjQuick">保存</n-button>
          </div>
        </template>
      </n-card>
    </n-modal>

    <n-modal v-model:show="showRename" style="width:400px">
      <n-card title="编辑工作流名称" :bordered="false" size="small">
        <n-input ref="renameInputRef" v-model:value="renameName" placeholder="请输入工作流名称"
          show-count :maxlength="80" @keyup.enter="saveRename" />
        <template #footer>
          <div class="kf-flex" style="justify-content:flex-end">
            <n-button size="small" @click="showRename = false">取消</n-button>
            <n-button size="small" type="primary" :loading="renameSaving" @click="saveRename">保存</n-button>
          </div>
        </template>
      </n-card>
    </n-modal>

    <RunWorkflowModal
      v-model:show="showRun"
      :pipeline-id="runTarget?.id"
      :project-id="runTarget?.project_id"
      :pipeline-name="runTarget?.name"
      :default-branch="runBranch"
      :prefill-params="runPrefillParams"
      @triggered="(r) => r.run_id ? router.push('/runs/' + r.run_id) : router.push('/builds?id=' + r.build_id)"
    />
  </div>
</template>

<style scoped>
/* Full-height flush split layout (VS Code / Linear style) */
.pipe-shell {
  display: flex;
  height: calc(100vh - var(--kf-header-h));
  overflow: hidden;
  background: var(--kf-bg);
}
.pipe-empty-wrap {
  flex: 1;
  display: flex;
  align-items: center;
  justify-content: center;
}
.tree-panel {
  width: 256px;
  flex: 0 0 256px;
  height: 100%;
  background: var(--kf-surface);
  border-right: 1px solid var(--kf-border);
  display: flex;
  flex-direction: column;
  overflow: hidden;
}
.tree-collapsed-bar {
  width: 40px;
  flex: 0 0 40px;
  height: 100%;
  background: var(--kf-surface);
  border-right: 1px solid var(--kf-border);
  padding: 10px 0;
  display: flex;
  justify-content: center;
}
.tree-hd {
  padding: 12px 12px 10px;
  border-bottom: 1px solid var(--kf-border);
  display: flex;
  flex-direction: column;
  gap: 8px;
  flex-shrink: 0;
}
.tree-hd-top { display: flex; align-items: center; justify-content: space-between; gap: 6px; }
.tree-hd-title { display: flex; flex-direction: column; gap: 1px; font-size: 13px; color: var(--kf-ink); line-height: 1.25; }
.tree-meta { font-size: 11px; color: var(--kf-muted); font-weight: 400; }
.tree-hd-acts { display: flex; align-items: center; gap: 2px; }
.tree-icon-btn {
  width: 26px;
  height: 26px;
  border-radius: var(--kf-radius-sm);
  border: 1px solid transparent;
  background: transparent;
  color: var(--kf-muted);
  display: inline-flex;
  align-items: center;
  justify-content: center;
  cursor: pointer;
  transition: background-color 0.12s, color 0.12s;
}
.tree-icon-btn:hover { background: var(--kf-surface-soft); color: var(--kf-ink); }
.tree-icon-btn.spinning svg { animation: kfSpin 0.9s linear infinite; }
@keyframes kfSpin { to { transform: rotate(360deg); } }

.tree-list { flex: 1; overflow-y: auto; padding: 6px 0; }
.tree-foot { padding: 8px 10px; border-top: 1px solid var(--kf-border); flex-shrink: 0; }
.tree-new-proj {
  width: 100%;
  height: 30px;
  border-radius: var(--kf-radius-sm);
  border: 1px solid var(--kf-border);
  background: var(--kf-surface-soft);
  color: var(--kf-ink-2);
  font-size: 12.5px;
  font-weight: 500;
  display: inline-flex;
  align-items: center;
  justify-content: center;
  gap: 5px;
  cursor: pointer;
  transition: border-color 0.12s, color 0.12s, background-color 0.12s;
}
.tree-new-proj:hover { border-color: var(--kf-primary-border); color: var(--kf-primary); background: var(--kf-primary-soft); }

/* 3-tier full-width rows with clean indentation */
.p-node.spaced { margin-top: 8px; }
.p-row, .w-row, .job-row {
  position: relative;
  display: flex;
  align-items: center;
  gap: 6px;
  cursor: pointer;
  user-select: none;
  color: var(--kf-ink-2);
  transition: background-color 0.12s, color 0.12s;
}
.p-row { padding: 6px 10px 6px 8px; font-size: 13px; font-weight: 600; color: var(--kf-ink); }
.w-row { padding: 5px 10px 5px 22px; font-size: 12.5px; }
.job-row { padding: 4px 10px 4px 48px; font-size: 12px; color: var(--kf-muted); }
.job-row::before {
  content: '';
  position: absolute;
  left: 29px;
  top: 0;
  bottom: 0;
  width: 1px;
  background: var(--kf-border);
}

.p-row:hover, .w-row:hover, .job-row:hover { background: var(--kf-surface-soft); color: var(--kf-ink); }
.p-row.active, .w-row.active {
  background: var(--kf-sider-active-bg);
  color: var(--kf-primary);
  font-weight: 600;
}
.p-row.active::after, .w-row.active::after {
  content: '';
  position: absolute;
  left: 0;
  top: 4px;
  bottom: 4px;
  width: 2.5px;
  border-radius: 99px;
  background: var(--kf-primary);
}
.pg-arrow, .wf-arrow { color: var(--kf-muted); width: 14px; flex: 0 0 14px; display: inline-flex; align-items: center; justify-content: center; }
.tree-ico { color: var(--kf-muted); flex-shrink: 0; }
.p-row.active .proj-ico, .w-row.active .wf-ico { color: var(--kf-primary); }
.p-name { flex: 1; min-width: 0; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
.p-count { font-size: 11px; color: var(--kf-muted); font-weight: 400; padding: 0 2px; flex-shrink: 0; }
.w-title, .job-title { flex: 1; min-width: 0; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
.ex-badge {
  font-size: 10.5px;
  line-height: 16px;
  padding: 0 5px;
  border-radius: 4px;
  border: 1px solid var(--kf-border);
  background: var(--kf-surface-soft);
  color: var(--kf-muted);
  font-weight: 500;
  flex-shrink: 0;
}
.ex-badge.subtle { opacity: 0.85; }
.row-actions {
  display: flex;
  gap: 2px;
  width: 0;
  overflow: hidden;
  opacity: 0;
  flex: 0 0 auto;
  transition: opacity .12s;
}
.p-row:hover .row-actions,
.w-row:hover .row-actions,
.row-actions:focus-within {
  width: auto;
  opacity: 1;
}
.row-act {
  border: 0;
  background: transparent;
  cursor: pointer;
  width: 20px;
  height: 20px;
  display: inline-flex;
  align-items: center;
  justify-content: center;
  color: var(--kf-muted);
  border-radius: 4px;
}
.row-act:hover { background: var(--kf-surface-hover); color: var(--kf-primary); }
.empty-add-row {
  width: 100%;
  border: none;
  background: transparent;
  display: flex;
  align-items: center;
  gap: 5px;
  padding: 5px 10px 5px 42px;
  font-size: 12px;
  color: var(--kf-muted);
  cursor: pointer;
  transition: color 0.12s, background-color 0.12s;
}
.empty-add-row:hover { color: var(--kf-primary); background: var(--kf-surface-soft); }
.hl { background: var(--kf-warn-bg); color: var(--kf-warn-ink); padding: 0 1px; border-radius: 2px; }
.p-row:focus-visible, .w-row:focus-visible, .link:focus-visible, .hist-id:focus-visible, .row-act:focus-visible { outline: 2px solid var(--kf-primary-border); outline-offset: -2px; }
@media (hover: none) { .row-actions { width: auto; opacity: 1; } }

.dot { width: 6px; height: 6px; border-radius: 50%; flex: 0 0 6px; background: var(--kf-border-strong); }
.job-dot { width: 5px; height: 5px; flex: 0 0 5px; }
.dot.ok, .dot.succeeded { background: #16a34a; }
.dot.bad, .dot.failed { background: #ef4444; }
.dot.wait, .dot.waiting_approval { background: #f59e0b; }
.dot.run, .dot.running { background: var(--kf-primary); animation: dotpulse 1.5s infinite; }
.dot.queue, .dot.queued { background: #94a3b8; }
.dot.idle { background: var(--kf-border-strong); }
@keyframes dotpulse { 0% { box-shadow: 0 0 0 0 var(--kf-primary-soft); } 100% { box-shadow: 0 0 0 5px transparent; } }

/* Right detail panel */
.detail-panel {
  flex: 1;
  min-width: 0;
  height: 100%;
  overflow-y: auto;
  padding: 18px 24px 36px;
}
.d-head { display: flex; align-items: flex-start; justify-content: space-between; gap: 14px; margin-bottom: 12px; flex-wrap: wrap; }
.d-title { margin: 0 0 5px; font-size: 19px; font-weight: 700; color: var(--kf-ink); display: flex; align-items: center; gap: 8px; flex-wrap: wrap; letter-spacing: -0.015em; }
.d-sub { display: flex; align-items: center; gap: 7px; flex-wrap: wrap; font-size: 12px; color: var(--kf-muted); }
.inline-state { display: inline-flex; align-items: center; gap: 5px; color: var(--kf-ink-2); }

.kpi-grid { display: grid; grid-template-columns: repeat(4, minmax(0, 1fr)); gap: 12px; margin-bottom: 14px; }
.kpi-lb { font-size: 11.5px; color: var(--kf-muted); }
.kpi-vl { font-size: 22px; font-weight: 700; line-height: 1.2; color: var(--kf-ink); font-variant-numeric: tabular-nums; }
.kpi-ft { font-size: 11.5px; color: var(--kf-muted); }

.d-card { margin-bottom: 14px; }
.two-col { display: grid; grid-template-columns: minmax(0, 1.3fr) minmax(0, 1fr); gap: 14px; }
.two-col > * { min-width: 0; }
.env-kv-row { display: flex; align-items: center; justify-content: space-between; gap: 10px; padding: 6px 0; border-bottom: 1px dashed var(--kf-border); font-size: 12px; }
.env-kv-row:last-child { border-bottom: none; }
.kv { display: grid; grid-template-columns: 88px minmax(0, 1fr); row-gap: 9px; column-gap: 10px; font-size: 12px; align-items: center; }
.kv .k { color: var(--kf-muted); }
.kv .v { min-width: 0; overflow-wrap: anywhere; word-break: break-all; color: var(--kf-ink-2); }
.proj-note { display: flex; align-items: flex-start; gap: 7px; margin-top: 6px; font-size: 12px; line-height: 1.55; color: var(--kf-ink-2); white-space: pre-wrap; overflow-wrap: anywhere; }
.proj-note-label { flex-shrink: 0; padding: 1px 5px; font-size: 11px; line-height: 1.4; color: var(--kf-muted); background: var(--kf-surface-soft); border: 1px solid var(--kf-border); border-radius: 4px; }
.cfg-env-list { display: flex; flex-direction: column; gap: 4px; }
.cfg-env-row { display: flex; align-items: flex-start; gap: 8px; min-width: 0; font-size: 12px; }
.cfg-env-key { flex-shrink: 0; color: var(--kf-primary); word-break: break-all; }
.cfg-env-val { min-width: 0; color: var(--kf-ink-2); white-space: pre-wrap; overflow-wrap: anywhere; }
.cfg-env-val.secret { color: var(--kf-muted); }
.cfg-param-list { display: flex; flex-direction: column; gap: 6px; }
.cfg-param-row { padding: 8px 10px; background: var(--kf-surface-soft); border: 1px solid var(--kf-border); border-radius: var(--kf-radius-sm); }
.cfg-param-head { display: flex; align-items: center; gap: 6px; flex-wrap: wrap; }
.cfg-param-head b { font-weight: 600; color: var(--kf-ink); }
.cfg-param-key { font-size: 11px; color: var(--kf-muted); }
.cfg-param-meta { display: flex; align-items: center; gap: 10px; flex-wrap: wrap; margin-top: 4px; font-size: 11.5px; color: var(--kf-muted); }
.cfg-param-meta b { color: var(--kf-ink-2); font-weight: 500; }
.link { color: var(--kf-primary); cursor: pointer; font-weight: 600; }
.link:hover { text-decoration: underline; }
.row-ops { display: inline-flex; gap: 10px; align-items: center; }

.clickable-step { cursor: pointer; transition: border-color .15s, box-shadow .15s; }
.clickable-step:hover { border-color: var(--kf-primary); box-shadow: 0 2px 8px var(--kf-primary-soft); }

/* Zero-scroll vertical stage preview graph with SVG Bezier curves */
.st-graph-wrap {
  position: relative;
  overflow-x: auto;
  padding: 14px 16px;
  border-radius: var(--kf-radius-sm);
  border: 1px solid var(--kf-border);
  background-color: var(--kf-bg);
  background-image: radial-gradient(var(--kf-canvas-dot) 1px, transparent 1px);
  background-size: 18px 18px;
}
.st-svg {
  position: absolute;
  inset: 0;
  pointer-events: none;
  z-index: 1;
}
.st-graph {
  position: relative;
  z-index: 2;
  display: flex;
  align-items: flex-start;
  gap: 40px;
}
.st-col {
  flex: 1 1 0;
  min-width: 170px;
  max-width: 280px;
  display: flex;
  flex-direction: column;
  gap: 8px;
}
.st-col-hd {
  display: flex;
  align-items: center;
  padding: 0 2px;
}
.st-stage-pill {
  font-size: 11px;
  font-weight: 600;
  padding: 2px 9px;
  border-radius: 999px;
  background: var(--kf-surface);
  color: var(--kf-ink-2);
  border: 1px solid var(--kf-border);
}
.st-stage-pill.parallel {
  background: var(--kf-purple-bg);
  color: var(--kf-purple-ink);
  border-color: var(--kf-purple-border);
}
.st-col-jobs { display: flex; flex-direction: column; gap: 8px; }
.st-job {
  position: relative;
  border: 1px solid var(--kf-border);
  border-radius: var(--kf-radius-sm);
  background: var(--kf-surface-soft);
  padding: 8px;
  display: flex;
  flex-direction: column;
  gap: 6px;
  transition: border-color 0.14s ease, box-shadow 0.14s ease;
}
.st-job.related {
  border-color: var(--kf-primary-border);
}
.st-job.active {
  border-color: var(--kf-primary);
  box-shadow: 0 0 0 2px var(--kf-primary-soft);
}
.st-port {
  position: absolute;
  top: 22px;
  width: 7px;
  height: 7px;
  border-radius: 50%;
  background: var(--kf-surface);
  border: 1.5px solid var(--kf-border-strong);
  transition: all 0.14s ease;
}
.st-port.st-in { left: -4px; }
.st-port.st-out { right: -4px; }
.st-port.active {
  width: 9px;
  height: 9px;
  border-color: var(--kf-primary);
  background: var(--kf-primary-soft);
}
.st-job-hd {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 6px;
  font-size: 12px;
}
.st-job-name { font-weight: 600; color: var(--kf-ink); overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
.st-job-tgt {
  font-size: 10.5px;
  color: var(--kf-muted);
  border: 1px solid var(--kf-border);
  background: var(--kf-surface);
  padding: 0 5px;
  border-radius: 4px;
  white-space: nowrap;
  flex-shrink: 0;
}
.st-steps { display: flex; flex-direction: column; gap: 2px; padding: 2px 0; }
/* 时间线样式：编号圆点 + 竖向连线 */
.st-step {
  position: relative;
  display: flex;
  align-items: center;
  gap: 8px;
  padding: 5px 8px 5px 6px;
  border-radius: 5px;
  cursor: pointer;
  transition: background-color 0.12s;
}
.st-step + .st-step::before {
  content: '';
  position: absolute;
  left: 15px;
  top: -6px;
  height: 10px;
  border-left: 1.5px solid var(--kf-border-strong);
}
.st-step:hover { background: var(--kf-surface); }
.st-step-idx {
  flex-shrink: 0;
  width: 19px;
  height: 19px;
  border-radius: 50%;
  display: inline-flex;
  align-items: center;
  justify-content: center;
  font-size: 10.5px;
  font-weight: 700;
  color: var(--st-accent, var(--kf-primary));
  background: color-mix(in srgb, var(--st-accent, var(--kf-primary)) 12%, var(--kf-surface));
  border: 1.5px solid var(--st-accent, var(--kf-primary));
  transition: background-color 0.12s, color 0.12s;
}
.st-step:hover .st-step-idx { color: #fff; background: var(--st-accent, var(--kf-primary)); }
.st-step-name { flex: 1; min-width: 0; font-size: 12px; font-weight: 500; color: var(--kf-ink); overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
.st-step-kind { font-size: 10.5px; color: var(--kf-muted); white-space: nowrap; flex-shrink: 0; }

/* Single-job linear flow */
.flow-chain { display: flex; align-items: flex-start; overflow-x: auto; padding: 4px 0 6px; }
/* 时间线：顶部编号圆点 + 横向连线，下方步骤卡片 */
.flow-step { display: flex; flex-direction: column; gap: 10px; flex-shrink: 0; }
.fs-rail { display: flex; align-items: center; height: 22px; }
.fs-dot {
  flex-shrink: 0;
  width: 22px;
  height: 22px;
  border-radius: 50%;
  display: inline-flex;
  align-items: center;
  justify-content: center;
  font-size: 11px;
  font-weight: 700;
  color: var(--fs-accent, var(--kf-primary));
  background: color-mix(in srgb, var(--fs-accent, var(--kf-primary)) 12%, var(--kf-surface));
  border: 1.5px solid var(--fs-accent, var(--kf-primary));
}
.fs-line { flex: 1; height: 1.5px; margin: 0 6px; background: var(--kf-border-strong); }
.flow-step.last .fs-line { display: none; }
.flow-col { display: flex; flex-direction: column; gap: 5px; flex-shrink: 0; margin-right: 28px; }
.flow-step.last .flow-col { margin-right: 0; }
.flow-col.parallel { border: 1px dashed var(--kf-primary-border); background: var(--kf-primary-soft); border-radius: var(--kf-radius-sm); padding: 5px; }
.col-parallel-tag { font-size: 11px; font-weight: 600; color: var(--kf-primary); text-align: center; }
.flow-node { width: 176px; border: 1px solid var(--kf-border); border-radius: var(--kf-radius-sm); padding: 7px 10px; background: var(--kf-surface); }
.fn-kind { font-size: 11px; font-weight: 600; line-height: 1.35; }
.fn-name { font-weight: 600; font-size: 12px; color: var(--kf-ink); line-height: 1.4; white-space: nowrap; overflow: hidden; text-overflow: ellipsis; }
.fn-cmd { font-size: 11px; line-height: 1.35; color: var(--kf-muted); white-space: nowrap; overflow: hidden; text-overflow: ellipsis; }

.hist-list { margin-top: 4px; overflow-x: auto; }
.hist-row { display: grid; grid-template-columns: 56px 78px 80px 56px 110px 1fr 34px 34px; min-width: 640px; align-items: center; gap: 8px; font-size: 12px; padding: 6px 0; border-top: 1px dashed var(--kf-border); color: var(--kf-ink-2); }
.hist-row > span { white-space: nowrap; }
.hist-row:first-child { border-top: none; }
.run-list { display: flex; flex-direction: column; }
.run-block { border-top: 1px dashed var(--kf-border); }
.run-block:first-child { border-top: none; }
.run-row { display: flex; align-items: center; gap: 10px; padding: 7px 6px; cursor: pointer; font-size: 12px; border-radius: var(--kf-radius-sm); color: var(--kf-ink-2); }
.run-row:hover { background: var(--kf-surface-soft); }
.run-wf { font-weight: 600; color: var(--kf-ink); min-width: 110px; }
.run-plan { display: flex; align-items: stretch; gap: 10px; padding: 6px 2px 12px; overflow-x: auto; }
.plan-node { display: flex; align-items: center; padding: 0 12px; border-radius: var(--kf-radius-sm); background: var(--kf-surface-soft); border: 1px solid var(--kf-border); color: var(--kf-ink); font-weight: 600; font-size: 12px; white-space: nowrap; flex-shrink: 0; }
.plan-arrow { display: flex; align-items: center; color: var(--kf-muted); flex-shrink: 0; }
.plan-jobs { display: flex; gap: 10px; flex: 1; min-width: 0; }
.plan-job { flex: 1; min-width: 150px; border: 1px solid var(--kf-border); border-left: 3px solid var(--kf-border-strong); border-radius: var(--kf-radius-sm); padding: 8px 10px; cursor: pointer; background: var(--kf-surface); color: var(--kf-ink); }
.plan-job:hover { border-color: var(--kf-primary-border); }
.plan-job.st-succeeded { border-left-color: #16a34a; }
.plan-job.st-failed { border-left-color: #ef4444; }
.plan-job.st-running, .plan-job.st-waiting_approval { border-left-color: var(--kf-primary); }
.plan-job-head { display: flex; justify-content: space-between; gap: 8px; align-items: center; margin-bottom: 4px; font-size: 12px; }
.plan-step { display: inline-block; padding: 0 5px; margin-left: 4px; border-radius: 5px; background: var(--kf-surface-soft); color: var(--kf-ink-2); }
.plan-step.st-succeeded { color: var(--kf-success-ink); background: var(--kf-success-bg); }
.plan-step.st-failed { color: var(--kf-danger-ink); background: var(--kf-danger-bg); }
.hist-head { color: var(--kf-muted); font-size: 11px; padding: 2px 0 5px; }
.hist-id { cursor: pointer; color: var(--kf-primary); }
.hist-id:hover { text-decoration: underline; }
.hist-branch, .hist-trigger { overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }

.wf-run-row { display: flex; align-items: center; gap: 10px; padding: 8px 6px; border-top: 1px dashed var(--kf-border); border-radius: var(--kf-radius-sm); font-size: 12px; cursor: pointer; flex-wrap: wrap; color: var(--kf-ink-2); }
.wf-run-row:first-child { border-top: none; }
.wf-run-row:hover { background: var(--kf-surface-soft); }
.wf-run-jobs { display: flex; flex-wrap: wrap; gap: 6px; flex: 1; min-width: 0; }
.job-pill {
  display: inline-flex;
  align-items: center;
  gap: 5px;
  padding: 2px 8px;
  border-radius: 999px;
  background: var(--kf-surface-soft);
  border: 1px solid var(--kf-border);
  color: var(--kf-ink-2);
  font-size: 11px;
  font-weight: 500;
}
.job-pill.st-succeeded { background: var(--kf-surface-soft); border-color: var(--kf-border); color: var(--kf-ink-2); }
.job-pill.st-failed { background: var(--kf-danger-bg); border-color: var(--kf-danger-border); color: var(--kf-danger-ink); }
.job-pill.st-waiting_approval, .job-pill.st-awaiting_approval { background: var(--kf-warn-bg); border-color: var(--kf-warn-border); color: var(--kf-warn-ink); }
.job-pill.st-running { background: var(--kf-info-bg); border-color: var(--kf-info-border); color: var(--kf-info-ink); }

@media (max-width: 1100px) { .kpi-grid { grid-template-columns: repeat(2, 1fr); } .two-col { grid-template-columns: 1fr; } }
</style>
