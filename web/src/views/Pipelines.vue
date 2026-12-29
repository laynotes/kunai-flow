<script setup lang="ts">
import { computed, onMounted, onUnmounted, reactive, ref, watch } from 'vue'
import { useRoute, useRouter } from 'vue-router'
import { useDialog, useMessage } from 'naive-ui'
import {
  Plus, Play, MoreHorizontal, PanelLeftClose, PanelLeftOpen,
  ChevronRight, ChevronDown, RefreshCw, Search
} from 'lucide-vue-next'
import KfContextMenu, { type CtxItem } from '@/components/KfContextMenu.vue'
import RunWorkflowModal from '@/components/RunWorkflowModal.vue'
import { api, errMsg } from '@/api'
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
const wfTab = ref<'overview' | 'history' | 'config'>('overview')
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
onMounted(() => {
  load()
  timer = window.setInterval(() => { refreshedAt.value = Date.now(); load(true) }, 5000)
  document.addEventListener('click', onDocClick)
  window.addEventListener('keydown', onKeydown)
  window.addEventListener('scroll', onScrollClose, true)
  window.addEventListener('resize', onScrollClose)
})
onUnmounted(() => {
  if (timer) clearInterval(timer)
  document.removeEventListener('click', onDocClick)
  window.removeEventListener('keydown', onKeydown)
  window.removeEventListener('scroll', onScrollClose, true)
  window.removeEventListener('resize', onScrollClose)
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
    { key: 'edit-proj', label: '编辑项目' },
    { key: 'copy-repo', label: '复制仓库地址' },
    ...(session.role === 'admin' ? [{ divider: true }, { key: 'del-proj', label: '删除项目', danger: true }] : [])
  ]
  if (kind === 'workflow') return [
    { key: 'edit-wf', label: '画布 / YAML 编辑' },
    { key: 'run-wf', label: '手动触发' },
    { divider: true },
    { key: 'clone-wf', label: '克隆工作流' },
    ...(session.role === 'admin' ? [{ key: 'del-wf', label: '删除工作流', danger: true }] : [])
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
  else if (key === 'edit-proj') openProjectModal(obj)
  else if (key === 'copy-repo') copyText(obj.repo_url || obj.local_dir || '', '仓库地址已复制')
  else if (key === 'del-proj') confirmDeleteProject(obj)
  else if (key === 'edit-wf') openFlowEditor(obj.id)
  else if (key === 'run-wf') openRun(obj)
  else if (key === 'clone-wf') clonePipeline(obj)
  else if (key === 'del-wf') delPipeline(obj)
}

const toggling = ref<string[]>([])
async function toggleEnabled(p: any, enabled: boolean) {
  if (toggling.value.includes(p.id)) return
  toggling.value = [...toggling.value, p.id]
  try {
    await api.put(`/pipelines/${p.id}`, { project_id: p.project_id, name: p.name, trigger: p.trigger_kind, target: p.target_kind, server: p.target_server, steps: p.steps, toolchain: p.toolchain, env: p.env, artifacts: p.artifacts, enabled, repo_workflow_path: p.repo_workflow_path })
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
const projForm = ref({ name: '', codeMode: 'git', repo_url: '', local_dir: '', default_branch: 'main', git_token: '' })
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
    const list: string[] = r.branches || []
    if (list.length) {
      projBranchOptions.value = list.map(b => ({ label: b, value: b }))
      if (!list.includes(projForm.value.default_branch)) projForm.value.default_branch = list.includes('main') ? 'main' : list[0]
      message.success(`从仓库拉到 ${list.length} 个分支，可下拉选择`)
    } else message.warning('仓库里未发现分支（空仓库），可手动输入分支名')
  } catch (e) { message.warning(errMsg(e)) } finally { projBranchLoading.value = false }
}
async function autoFetchProjBranches() {
  if (!projForm.value.repo_url.trim()) return
  try {
    const r = await api.post('/git/branches', { repo_url: projForm.value.repo_url.trim(), token: projForm.value.git_token?.trim() || undefined })
    const list: string[] = r.branches || []
    if (list.length) {
      projBranchOptions.value = list.map(b => ({ label: b, value: b }))
      if (!list.includes(projForm.value.default_branch)) projForm.value.default_branch = list.includes('main') ? 'main' : list[0]
    }
  } catch { /* silent on blur */ }
}
function openProjectModal(pr?: any) {
  editProjId.value = pr?.id || null
  projGoFlow.value = true
  if (pr) {
    projForm.value = { name: pr.name, codeMode: pr.repo_url ? 'git' : 'local', repo_url: pr.repo_url || '', local_dir: pr.local_dir || '', default_branch: pr.default_branch || 'main', git_token: '' }
    editProjHasToken.value = !!pr.git_cred_id
  } else {
    projForm.value = { name: '', codeMode: 'git', repo_url: '', local_dir: '', default_branch: 'main', git_token: '' }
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
      repo_url: projForm.value.codeMode === 'git' ? projForm.value.repo_url.trim() : '',
      local_dir: projForm.value.codeMode === 'local' ? projForm.value.local_dir.trim() : '',
      default_branch: projForm.value.default_branch.trim() || 'main',
      git_token: projForm.value.git_token?.trim() || undefined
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
function onWfMore(key: string, pl: any) { if (key === 'clone') clonePipeline(pl); else if (key === 'del') delPipeline(pl) }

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
  <div class="kf-page pipe-page">
    <n-empty v-if="!projects.length" description="还没有项目，先创建一个项目再添加工作流" style="margin:60px 0">
      <template #extra><n-button type="primary" @click="openProjectModal()">新建项目</n-button></template>
    </n-empty>

    <div v-else class="pipe-layout">
      <!-- 左侧项目树（支持折叠释放宽度） -->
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
              <span class="tree-count kf-num">{{ projects.length }} / {{ pipelines.length }}</span>
            </div>
            <div class="tree-hd-acts">
              <button type="button" class="tree-icon-btn" :class="{ spinning: refreshing }" :title="loadError ? '更新失败，点击重试' : (updatedText || '刷新')" @click="refreshNow">
                <RefreshCw :size="13.5" :stroke-width="1.8" />
              </button>
              <button type="button" class="tree-icon-btn primary" title="新建项目" @click="openProjectModal()">
                <Plus :size="14" :stroke-width="2" />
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
          <div v-for="g in treeProjects" :key="g.project.id" class="p-node">
            <div class="p-row" :class="{ active: selection.kind === 'project' && selection.id === g.project.id }"
              tabindex="0" role="button" @click="selectProject(g.project.id)" @keydown.enter="selectProject(g.project.id)"
              @keydown.space.prevent="selectProject(g.project.id)" @contextmenu="showCtx($event, 'project', g.project)">
              <span class="pg-arrow" @click.stop="toggleCollapse(g.project.id)">
                <ChevronRight v-if="isCollapsed(g.project.id)" :size="13" />
                <ChevronDown v-else :size="13" />
              </span>
              <span class="p-name"><template v-for="(part, i) in hlParts(g.project.name)" :key="i"><mark v-if="part.hit" class="hl">{{ part.t }}</mark><template v-else>{{ part.t }}</template></template></span>
              <span class="mini kf-num">{{ g.pipelines.length }}</span>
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
                  <span v-if="workflowJobs(pl).length > 1" class="wf-arrow" @click.stop="toggleWfCollapse(pl.id)">
                    <ChevronRight v-if="isWfCollapsed(pl.id)" :size="12" />
                    <ChevronDown v-else :size="12" />
                  </span>
                  <span v-else class="wf-arrow"></span>
                  <span class="dot" :class="statusDot(pl.id)"></span>
                  <span class="w-title" :title="pl.name"><template v-for="(part, i) in hlParts(pl.name)" :key="i"><mark v-if="part.hit" class="hl">{{ part.t }}</mark><template v-else>{{ part.t }}</template></template></span>
                  <span v-if="workflowJobs(pl).length > 1" class="mini kf-num">{{ workflowJobs(pl).length }} 任务</span>
                  <span v-else class="mini" :title="pl.target_kind === 'local' ? '本机执行' : pl.target_kind === 'docker' ? 'Docker' : 'SSH'">{{ pl.target_kind === 'local' ? '本机' : pl.target_kind === 'docker' ? 'DK' : 'SSH' }}</span>
                  <span class="row-actions">
                    <button type="button" class="row-act" title="手动触发" @click.stop="openRun(pl)"><Play :size="11.5" /></button>
                    <button type="button" class="row-act" title="更多操作" @click="openCtxAt($event, 'workflow', pl)"><MoreHorizontal :size="13" /></button>
                  </span>
                </div>
                <div v-if="workflowJobs(pl).length > 1 && !isWfCollapsed(pl.id)" class="job-list">
                  <div v-for="j in workflowJobs(pl)" :key="j.key" class="job-row" tabindex="0" role="button"
                    @click="openJob(pl, j, g.project.id)" @keydown.enter="openJob(pl, j, g.project.id)" @contextmenu="showCtx($event, 'workflow', pl)">
                    <span class="dot" :class="jobDot(jobStatus(pl, j))"></span>
                    <span class="w-title">{{ j.name }}</span>
                    <span class="mini">{{ j.target === 'ssh' ? (j.server || 'SSH') : j.target === 'docker' ? 'DK' : '本机' }}</span>
                  </div>
                </div>
              </template>
              <div v-if="!g.pipelines.length" class="kf-muted" style="padding:6px 10px;font-size:11.5px">还没有工作流，<span class="link" tabindex="0" role="button" @click="openNewInProject(g.project)" @keydown.enter="openNewInProject(g.project)">+ 新建</span></div>
            </div>
          </div>
          <div v-if="!treeProjects.length" class="kf-muted" style="padding:18px;text-align:center">无匹配项目或工作流</div>
        </div>
      </aside>

      <!-- 右侧详情 -->
      <section class="detail-panel">
        <!-- 项目详情 -->
        <template v-if="!selectedWorkflow && selectedProject">
          <div class="d-head">
            <div>
              <h1 class="d-title">{{ selectedProject.name }} <n-tag size="small" :bordered="false" type="info">项目</n-tag>
                <n-tag size="small" :bordered="false" type="gray">{{ pipelines.filter((p: any) => p.project_id === selectedProject.id).length }} 条工作流</n-tag>
                <n-tag v-if="selectedProject.git_cred_id" size="small" :bordered="false" type="success">私有仓库凭据</n-tag>
              </h1>
              <div class="d-sub">
                <span class="kf-mono">{{ selectedProject.repo_url || selectedProject.local_dir || '未配置源码' }}</span>
                <n-tag size="tiny" :bordered="false">@ {{ selectedProject.default_branch }}</n-tag>
                <span class="kf-muted">创建于 {{ toLocal(selectedProject.created_at) }}</span>
              </div>
            </div>
            <div class="kf-flex" style="gap:8px">
              <n-button size="small" type="primary" :loading="runningAll" @click="runAllProjectWorkflows(selectedProject)">▶ 执行全部工作流</n-button>
              <n-button size="small" @click="openNewInProject(selectedProject)">＋ 新建工作流</n-button>
              <n-button size="small" :loading="syncing" @click="syncProjectWorkflows(selectedProject)">同步仓库工作流</n-button>
              <n-button size="small" @click="openProjectModal(selectedProject)">编辑项目</n-button>
            </div>
          </div>

          <div class="kpi-grid">
            <div class="kf-kpi-card clickable" @click="router.push('/builds')"><div class="kpi-lb">累计构建</div><div class="kpi-vl">{{ projectStats(selectedProject).total }}</div><div class="kpi-ft">成功 {{ projectStats(selectedProject).succ }} · 失败 {{ projectStats(selectedProject).total - projectStats(selectedProject).succ }}</div></div>
            <div class="kf-kpi-card"><div class="kpi-lb">构建成功率</div><div class="kpi-vl" :style="{ color: (projectStats(selectedProject).rate ?? 0) >= 80 ? 'var(--kf-success-ink)' : 'var(--kf-warn-ink)' }">{{ projectStats(selectedProject).rate === null ? '—' : projectStats(selectedProject).rate + '%' }}</div><div class="kpi-ft">仅统计已结束构建</div></div>
            <div class="kf-kpi-card clickable" @click="openBuild(projectStats(selectedProject).last?.id)"><div class="kpi-lb">最近一次构建</div><div class="kpi-vl" style="font-size:16px;padding-top:4px">{{ projectStats(selectedProject).last ? `${durationText(projectStats(selectedProject).last)} · ${buildStatusMap[projectStats(selectedProject).last.status]?.label || projectStats(selectedProject).last.status}` : '—' }}</div><div class="kpi-ft">{{ projectStats(selectedProject).last ? '#' + projectStats(selectedProject).last.id.slice(0, 8) : '尚未触发' }}</div></div>
            <div class="kf-kpi-card"><div class="kpi-lb">部署环境</div><div class="kpi-vl">{{ envsOf(selectedProject.id).length }}</div><div class="kpi-ft">{{ envsOf(selectedProject.id).map((e: any) => e.name).join(' / ') || '未配置' }}</div></div>
          </div>

          <n-card size="small" class="d-card">
            <template #header><div class="kf-flex" style="justify-content:space-between;width:100%"><b>项目工作流</b><n-button size="tiny" text type="primary" @click="router.push('/scheduler')">调度中心 →</n-button></div></template>
            <n-table :bordered="false" :single-line="false" size="small">
              <thead><tr><th>工作流</th><th>启用</th><th>执行位置</th><th>最近状态</th><th style="text-align:right">操作</th></tr></thead>
              <tbody>
                <tr v-for="pl in pipelines.filter((p: any) => p.project_id === selectedProject.id)" :key="pl.id">
                  <td><span class="link" tabindex="0" role="button" @click="selectWorkflow(pl.id, selectedProject.id)" @keydown.enter="selectWorkflow(pl.id, selectedProject.id)">{{ pl.name }}</span> <n-tag v-if="pl.repo_workflow_path" size="tiny" :bordered="false" type="warning">仓库 YAML</n-tag></td>
                  <td><span class="kf-flex" style="gap:6px"><n-switch :value="pl.enabled" :loading="toggling.includes(pl.id)" size="small" @update:value="(v: boolean) => toggleEnabled(pl, v)" /><span class="kf-muted">{{ pl.enabled ? '已启用' : '已停用' }}</span></span></td>
                  <td><n-tag size="tiny" :bordered="false" :type="pl.target_kind === 'local' ? 'success' : 'primary'">{{ pl.target_kind === 'local' ? '本机' : pl.target_kind === 'docker' ? 'Docker' : pl.target_kind === 'ssh' ? 'SSH 服务器' : '异机' }}</n-tag></td>
                  <td><span class="dot" :class="statusDot(pl.id)" style="display:inline-block;margin-right:6px"></span>{{ buildStatusMap[pipelineBuilds(pl.id)[0]?.status]?.label || '未运行' }}</td>
                  <td style="text-align:right"><n-button size="tiny" text type="primary" @click="selectWorkflow(pl.id, selectedProject.id)">详情</n-button></td>
                </tr>
                <tr v-if="!pipelines.some((p: any) => p.project_id === selectedProject.id)"><td colspan="5" class="kf-muted">该项目还没有工作流，<n-button size="tiny" text type="primary" @click="openNewInProject(selectedProject)">＋ 新建工作流</n-button></td></tr>
              </tbody>
            </n-table>
          </n-card>

          <n-card size="small" class="d-card">
            <template #header><div class="kf-flex" style="justify-content:space-between;width:100%"><b>工作流运行（总体链路）</b><n-button size="tiny" text type="primary" @click="router.push('/builds')">全部构建记录 →</n-button></div></template>
            <div v-if="projectRuns(selectedProject.id).length" class="run-list">
              <div v-for="(r, ri) in projectRuns(selectedProject.id)" :key="r.id" class="run-block">
                <div class="run-row" @click="router.push('/runs/' + r.id)">
                  <n-tag size="tiny" :bordered="false" :type="buildStatusMap[r.status]?.type || 'info'">{{ buildStatusMap[r.status]?.label || r.status }}</n-tag>
                  <span class="kf-mono hist-id" :title="r.id">#{{ r.id.slice(0, 8) }}</span>
                  <span class="run-wf">{{ r.pipeline_name }}</span>
                  <span class="kf-muted">{{ r.branch || '-' }}</span>
                  <span class="kf-muted">{{ r.trigger_by }}</span>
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
            <div v-else class="kf-muted" style="padding:6px 0">还没有运行记录，点「手动触发」跑一次</div>
          </n-card>

          <div class="two-col">
            <n-card size="small" class="d-card">
              <template #header><b>仓库与配置</b></template>
              <div class="kv"><div class="k">仓库地址</div><div class="v kf-mono">{{ selectedProject.repo_url || selectedProject.local_dir || '—' }}</div>
                <div class="k">默认分支</div><div class="v"><n-tag size="tiny" :bordered="false">{{ selectedProject.default_branch }}</n-tag></div>
                <div class="k">Git 凭据</div><div class="v kf-muted">{{ selectedProject.git_cred_id ? '已配置加密凭据' : '未配置' }}</div>
                <div class="k">环境列表</div><div class="v">{{ envsOf(selectedProject.id).map((e: any) => e.name + ' (' + e.env_type + ')').join(' · ') || '—' }}</div>
              </div>
            </n-card>
            <n-card size="small" class="d-card">
              <template #header><b>环境与健康检查</b></template>
              <div v-if="envsOf(selectedProject.id).length">
                <div v-for="e in envsOf(selectedProject.id)" :key="e.id" class="env-kv-row">
                  <span><b>{{ e.name }}</b> <n-tag size="tiny" :bordered="false" type="info">{{ e.env_type }}</n-tag></span>
                  <span class="kf-muted kf-mono" style="font-size:11px">{{ e.config?.base_url || '未配置健康检查' }}</span>
                </div>
              </div>
              <div v-else class="kf-muted">暂无部署环境，可在「部署与回滚」新建</div>
            </n-card>
          </div>

          <n-card size="small" class="d-card">
            <template #header><div class="kf-flex" style="justify-content:space-between;width:100%"><b>最近构建记录（项目维度）</b><n-button size="tiny" text type="primary" @click="router.push('/builds')">全部构建记录 →</n-button></div></template>
            <n-table :bordered="false" :single-line="false" size="small">
              <thead><tr><th>状态</th><th>构建</th><th>工作流</th><th>分支</th><th>耗时</th><th>触发人</th><th>开始时间</th><th style="text-align:right">操作</th></tr></thead>
              <tbody>
                <tr v-for="b in projectBuilds(selectedProject.id).slice(0, 8)" :key="b.id">
                  <td><n-tag size="tiny" :bordered="false" :type="buildStatusMap[b.status]?.type || 'info'">{{ buildStatusMap[b.status]?.label || b.status }}</n-tag></td>
                  <td><span class="link kf-mono" tabindex="0" role="button" @click="router.push('/builds?id=' + b.id)" @keydown.enter="router.push('/builds?id=' + b.id)">#{{ b.id.slice(0, 8) }}</span></td>
                  <td><span class="link" tabindex="0" role="button" @click="selectWorkflow(b.pipeline_id, selectedProject.id)" @keydown.enter="selectWorkflow(b.pipeline_id, selectedProject.id)">{{ pipelines.find((p: any) => p.id === b.pipeline_id)?.name || b.pipeline_name || '已删除的流水线' }}</span></td>
                  <td>{{ b.branch || '-' }}</td><td>{{ durationText(b) }}</td><td class="kf-muted">{{ b.trigger_by }}</td>
                  <td class="kf-muted kf-mono" :title="timeAgo(b.started_at)">{{ toLocal(b.started_at) }}</td>
                  <td style="text-align:right"><span class="row-ops"><n-button size="tiny" text type="primary" @click="router.push('/builds?id=' + b.id)">日志</n-button><n-button size="tiny" text @click="rerunBuild(pipelines.find((p: any) => p.id === b.pipeline_id) || { id: b.pipeline_id, project_id: selectedProject.id }, b)">重跑</n-button></span></td>
                </tr>
                <tr v-if="!projectBuilds(selectedProject.id).length"><td colspan="8" class="kf-muted">暂无构建记录</td></tr>
              </tbody>
            </n-table>
          </n-card>
        </template>

        <!-- 工作流详情 -->
        <template v-else-if="selectedWorkflow">
          <div class="d-head">
            <div>
              <h1 class="d-title">{{ selectedWorkflow.name }}
                <n-tag size="small" :bordered="false" :type="selectedWorkflow.enabled ? 'success' : 'gray'">{{ selectedWorkflow.enabled ? '启用' : '停用' }}</n-tag>
                <n-tag size="small" :bordered="false" type="info">{{ selectedWorkflow.target_kind === 'local' ? '本机' : selectedWorkflow.target_kind === 'docker' ? 'Docker' : selectedWorkflow.target_kind === 'ssh' ? 'SSH 服务器' : '异机' }}</n-tag>
                <n-tag v-if="selectedWorkflow.repo_workflow_path" size="small" :bordered="false" type="warning">仓库 YAML 驱动</n-tag>
              </h1>
              <div class="d-sub">
                <span class="link" tabindex="0" role="button" @click="selectProject(selectedWorkflow.project_id)" @keydown.enter="selectProject(selectedWorkflow.project_id)">← {{ projects.find((p: any) => p.id === selectedWorkflow.project_id)?.name || '项目' }}</span>
                <span>·</span><span>最近构建 {{ buildStatusMap[workflowStats(selectedWorkflow).last?.status]?.label || '无' }}</span>
                <span>·</span><span class="kf-muted">成功率 {{ workflowStats(selectedWorkflow).rate === null ? '—' : workflowStats(selectedWorkflow).rate + '%' }}</span>
                <n-tag v-for="cb in cronBadges(selectedWorkflow)" :key="cb" size="tiny" :bordered="false" type="warning">{{ cb }}</n-tag>
              </div>
            </div>
            <div class="kf-flex" style="gap:8px">
              <n-button size="small" type="primary" @click="openRun(selectedWorkflow)">手动触发</n-button>
              <n-button size="small" @click="openFlowEditor(selectedWorkflow.id)">编辑画布</n-button>
              <n-dropdown trigger="click" :options="[{ label: '克隆工作流', key: 'clone' }, { label: '删除工作流', key: 'del' }]" @select="(k: string) => onWfMore(k, selectedWorkflow)">
                <n-button size="small">更多 ▾</n-button>
              </n-dropdown>
              <n-button size="small" @click="router.push('/scheduler')">定时调度</n-button>
            </div>
          </div>

          <n-tabs v-model:value="wfTab" type="line" size="small" style="margin-bottom:12px">
            <n-tab name="overview">概览与编排</n-tab>
            <n-tab name="history">运行历史</n-tab>
            <n-tab name="config">基础配置</n-tab>
          </n-tabs>

          <n-card v-if="wfTab === 'config'" size="small" class="d-card">
            <template #header><b>基础信息</b></template>
            <div class="kv">
              <div class="k">所属项目</div><div class="v"><span class="link" tabindex="0" role="button" @click="selectProject(selectedWorkflow.project_id)" @keydown.enter="selectProject(selectedWorkflow.project_id)">{{ projects.find((p: any) => p.id === selectedWorkflow.project_id)?.name }}</span> <span class="kf-muted kf-mono">{{ projects.find((p: any) => p.id === selectedWorkflow.project_id)?.repo_url || projects.find((p: any) => p.id === selectedWorkflow.project_id)?.local_dir }}</span></div>
              <div class="k">触发方式</div><div class="v">{{ selectedWorkflow.trigger_kind === 'webhook' ? 'Webhook' : selectedWorkflow.trigger_kind === 'cron' ? 'Cron 定时' : '手动触发' }} <n-tag v-for="cb in cronBadges(selectedWorkflow)" :key="cb" size="tiny" :bordered="false" type="warning">{{ cb }}</n-tag></div>
              <div class="k">工具链版本</div><div class="v">{{ Object.entries(selectedWorkflow.toolchain || {}).filter(([, v]) => v).map(([k, v]) => `${k.toUpperCase()} ${v}`).join(' · ') || '不限' }}</div>
              <div class="k">审批人</div><div class="v">{{ approvalLabel(selectedWorkflow) }}</div>
              <div class="k">工作流定义</div><div class="v kf-mono">{{ selectedWorkflow.repo_workflow_path || '平台画布 / YAML（可在编辑器切换）' }}</div>
              <div class="k">环境变量</div><div class="v kf-muted">{{ Object.keys(selectedWorkflow.env || {}).length }} 项（可在画布中引用 cred: 加密凭据，日志自动脱敏）</div>
            </div>
          </n-card>

          <n-card v-if="wfTab === 'overview'" size="small" class="d-card">
            <template #header><div class="kf-flex" style="justify-content:space-between;width:100%"><b>{{ workflowJobs(selectedWorkflow).length > 1 ? '编排预览（多任务并行 · ' + workflowJobs(selectedWorkflow).length + ' 个任务）' : 'DAG 编排预览（' + (selectedWorkflow.steps || []).length + ' 个节点）' }}</b><span class="kf-muted" style="font-size:11px">点击节点直达画布编辑</span></div></template>
            <div v-if="workflowJobs(selectedWorkflow).length > 1" class="pp-chain">
              <div class="pp-node">开始</div>
              <div class="pp-arrow">→</div>
              <div class="pp-stages">
                <template v-for="(stage, si) in previewStages(selectedWorkflow)" :key="si">
                  <div v-if="si > 0" class="pp-arrow">→</div>
                  <div class="pp-stage">
                    <div v-for="j in stage" :key="j.key" class="pp-branch">
                  <div class="pp-job-tag">
                    <div class="pp-job-title">{{ j.name }}</div>
                    <n-tag size="tiny" :bordered="false" type="info">{{ j.target === 'ssh' ? ('SSH · ' + (j.server || '')) : j.target === 'docker' ? 'Docker' : '本机' }}</n-tag>
                  </div>
                  <div class="pp-steps-row">
                    <template v-for="(s, si) in (j.steps || [])" :key="si">
                      <div class="pp-step clickable-step" :style="{ borderLeftColor: NODE_KINDS[s.kind]?.color || 'var(--kf-primary)' }" @click="openFlowEditor(selectedWorkflow.id, s.id)">
                        <div class="fn-kind" :style="{ color: NODE_KINDS[s.kind]?.color || 'var(--kf-muted)' }">{{ NODE_KINDS[s.kind]?.label || s.kind }}</div>
                        <div class="fn-name">{{ s.name }}</div>
                        <div class="fn-cmd kf-mono">{{ stepSummary(s) }}</div>
                      </div>
                      <span v-if="si < (j.steps || []).length - 1" class="pp-mini-arrow">→</span>
                    </template>
                    <div v-if="!(j.steps || []).length" class="kf-muted" style="font-size:11px">暂无步骤</div>
                  </div>
                </div>
                  </div>
                </template>
              </div>
              <div class="pp-arrow">→</div>
              <div class="pp-node">结束</div>
            </div>
            <div v-else class="flow-chain">
              <template v-for="(col, ci) in flowColumns(selectedWorkflow)" :key="ci">
                <div class="flow-col" :class="{ parallel: col.length > 1 }">
                  <div v-if="col.length > 1" class="col-parallel-tag">并行 ×{{ col.length }}</div>
                  <div v-for="(s, si) in col" :key="si" class="flow-node clickable-step" :style="{ borderLeftColor: NODE_KINDS[s.kind]?.color || 'var(--kf-primary)' }" @click="openFlowEditor(selectedWorkflow.id, s.id)">
                    <div class="fn-kind" :style="{ color: NODE_KINDS[s.kind]?.color || 'var(--kf-muted)' }">{{ NODE_KINDS[s.kind]?.label || s.kind }}<span v-if="s.if_expr" style="color:var(--kf-purple-ink)"> · if</span></div>
                    <div class="fn-name">{{ s.name }}</div>
                    <div class="fn-cmd kf-mono">{{ stepSummary(s) }}</div>
                  </div>
                </div>
                <div v-if="ci < flowColumns(selectedWorkflow).length - 1" class="flow-arrow">→</div>
              </template>
              <span v-if="!flowColumns(selectedWorkflow).length" class="kf-muted">暂无步骤</span>
            </div>
          </n-card>

          <n-card v-if="wfTab === 'overview' || wfTab === 'history'" size="small" class="d-card">
            <template #header><div class="kf-flex" style="justify-content:space-between;width:100%"><b>{{ workflowJobs(selectedWorkflow).length > 1 ? '最近运行（每次执行含 ' + workflowJobs(selectedWorkflow).length + ' 个任务）' : '最近运行历史' }}</b><n-button size="tiny" text type="primary" @click="router.push('/builds')">全部构建记录 →</n-button></div></template>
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
                  <span class="kf-muted">{{ durationText(b) }}</span>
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
    </div>

    <KfContextMenu :show="ctx.show" :x="ctx.x" :y="ctx.y" :items="ctx.items" @select="onCtxSelect" />

    <n-modal v-model:show="showProjModal" style="width:540px">
      <n-card :title="editProjId ? '编辑项目' : '新建项目'" :bordered="false" size="small">
        <n-form label-width="100" size="small">
          <n-form-item label="项目名称"><n-input v-model:value="projForm.name" placeholder="例如：订单中心服务" /></n-form-item>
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
.pipe-page { padding-top: 14px; }
.pipe-layout { display: flex; gap: 14px; align-items: flex-start; min-height: calc(100vh - var(--kf-header-h) - 36px); }
.tree-panel {
  width: 248px;
  flex: 0 0 248px;
  background: var(--kf-surface);
  border: 1px solid var(--kf-border);
  border-radius: var(--kf-radius);
  overflow: hidden;
  box-shadow: var(--kf-shadow-sm);
}
.tree-collapsed-bar {
  width: 36px;
  flex: 0 0 36px;
  background: var(--kf-surface);
  border: 1px solid var(--kf-border);
  border-radius: var(--kf-radius);
  padding: 8px 4px;
  display: flex;
  justify-content: center;
}
.tree-hd {
  padding: 10px 10px 9px;
  border-bottom: 1px solid var(--kf-border);
  display: flex;
  flex-direction: column;
  gap: 8px;
}
.tree-hd-top { display: flex; align-items: center; justify-content: space-between; gap: 6px; }
.tree-hd-title { display: flex; align-items: center; gap: 6px; font-size: 13px; color: var(--kf-ink); }
.tree-count {
  font-size: 11px;
  color: var(--kf-muted);
  background: var(--kf-surface-soft);
  padding: 0 6px;
  border-radius: 99px;
  border: 1px solid var(--kf-border);
}
.tree-hd-acts { display: flex; align-items: center; gap: 2px; }
.tree-icon-btn {
  width: 24px;
  height: 24px;
  border-radius: 5px;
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
.tree-icon-btn.primary { color: var(--kf-primary); }
.tree-icon-btn.primary:hover { background: var(--kf-primary-soft); }
.tree-icon-btn.spinning svg { animation: kfSpin 0.9s linear infinite; }
@keyframes kfSpin { to { transform: rotate(360deg); } }

.clickable-step { cursor: pointer; transition: border-color .15s, box-shadow .15s; }
.clickable-step:hover { border-color: var(--kf-primary); box-shadow: 0 2px 8px var(--kf-primary-soft); }
.tree-list { padding: 6px; max-height: calc(100vh - var(--kf-header-h) - 122px); min-height: 420px; overflow: auto; }
.p-node { margin-bottom: 3px; }
.p-row, .w-row {
  display: flex;
  align-items: center;
  gap: 6px;
  border-radius: var(--kf-radius-sm);
  cursor: pointer;
  user-select: none;
  color: var(--kf-ink-2);
  transition: background-color 0.12s, color 0.12s;
}
.p-row { padding: 6px 7px; font-size: 13px; font-weight: 500; }
.p-row:hover, .w-row:hover, .job-row:hover { background: var(--kf-surface-soft); color: var(--kf-ink); }
.p-row.active, .w-row.active { background: var(--kf-primary-soft); color: var(--kf-primary); font-weight: 600; }
.pg-arrow, .wf-arrow { color: var(--kf-muted); width: 14px; flex: 0 0 14px; display: inline-flex; align-items: center; justify-content: center; }
.p-name { flex: 1; min-width: 0; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
.mini {
  font-size: 11px;
  padding: 0 5px;
  border-radius: 4px;
  background: var(--kf-surface-soft);
  color: var(--kf-muted);
  font-weight: 500;
  flex-shrink: 0;
}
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
.hl { background: var(--kf-warn-bg); color: var(--kf-warn-ink); padding: 0 1px; border-radius: 2px; }
.p-row:focus-visible, .w-row:focus-visible, .link:focus-visible, .hist-id:focus-visible, .row-act:focus-visible { outline: 2px solid var(--kf-primary-border); outline-offset: 1px; }
@media (hover: none) { .row-actions { width: auto; opacity: 1; } }

.w-list { margin: 2px 0 4px 12px; }
.w-row { padding: 5px 7px; margin: 1px 0; }
.job-list { margin: 2px 0 5px 18px; border-left: 1px dashed var(--kf-border-strong); padding-left: 5px; }
.job-row { display: flex; align-items: center; gap: 6px; padding: 4px 7px; border-radius: var(--kf-radius-sm); cursor: pointer; color: var(--kf-muted); font-size: 12px; }
.dot { width: 7px; height: 7px; border-radius: 50%; flex: 0 0 7px; background: var(--kf-border-strong); }
.dot.ok, .dot.succeeded { background: #16a34a; }
.dot.bad, .dot.failed { background: #ef4444; }
.dot.wait, .dot.waiting_approval { background: #f59e0b; }
.dot.run, .dot.running { background: var(--kf-primary); animation: dotpulse 1.5s infinite; }
.dot.queue, .dot.queued { background: #94a3b8; }
.dot.idle { background: var(--kf-border-strong); }
@keyframes dotpulse { 0% { box-shadow: 0 0 0 0 var(--kf-primary-soft); } 100% { box-shadow: 0 0 0 5px transparent; } }
.w-title { flex: 1; min-width: 0; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; font-size: 12.5px; }

.detail-panel { flex: 1; min-width: 0; }
.d-head { display: flex; align-items: flex-start; justify-content: space-between; gap: 14px; margin-bottom: 12px; flex-wrap: wrap; }
.d-title { margin: 0 0 5px; font-size: 18px; font-weight: 700; color: var(--kf-ink); display: flex; align-items: center; gap: 8px; flex-wrap: wrap; }
.d-sub { display: flex; align-items: center; gap: 8px; flex-wrap: wrap; font-size: 12px; color: var(--kf-muted); }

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
.link { color: var(--kf-primary); cursor: pointer; font-weight: 600; }
.link:hover { text-decoration: underline; }
.row-ops { display: inline-flex; gap: 10px; align-items: center; }

.flow-chain { display: flex; align-items: center; overflow-x: auto; padding: 4px 0 8px; }
.flow-col { display: flex; flex-direction: column; gap: 5px; flex-shrink: 0; }
.flow-col.parallel { border: 1px dashed var(--kf-primary-border); background: var(--kf-primary-soft); border-radius: var(--kf-radius-sm); padding: 5px; }
.col-parallel-tag { font-size: 11px; font-weight: 600; color: var(--kf-primary); text-align: center; }
.flow-node { width: 162px; border: 1px solid var(--kf-border); border-left: 3px solid var(--kf-primary); border-radius: var(--kf-radius-sm); padding: 6px 9px; background: var(--kf-surface); }
.fn-kind { font-size: 11px; font-weight: 600; line-height: 1.35; }
.fn-name { font-weight: 600; font-size: 12px; color: var(--kf-ink); line-height: 1.4; white-space: nowrap; overflow: hidden; text-overflow: ellipsis; }
.fn-cmd { font-size: 11px; line-height: 1.35; color: var(--kf-muted); white-space: nowrap; overflow: hidden; text-overflow: ellipsis; }
.flow-arrow { padding: 0 6px; color: var(--kf-muted); flex-shrink: 0; }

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

@media (max-width: 1100px) { .kpi-grid { grid-template-columns: repeat(2, 1fr); } .two-col { grid-template-columns: 1fr; } }

/* Multi-job preview chain: clean horizontal scroll, zero clipped cards */
.pp-chain { display: flex; align-items: center; gap: 8px; overflow-x: auto; padding: 6px 2px 10px; }
.pp-node { padding: 7px 11px; border-radius: var(--kf-radius-sm); background: var(--kf-surface-soft); border: 1px solid var(--kf-border); color: var(--kf-ink); font-weight: 600; font-size: 12px; white-space: nowrap; flex-shrink: 0; }
.pp-arrow { color: var(--kf-muted); flex-shrink: 0; }
.pp-stages { display: flex; align-items: center; gap: 8px; flex-shrink: 0; }
.pp-stage { display: flex; flex-direction: column; gap: 7px; flex-shrink: 0; }
.pp-branch { display: flex; align-items: center; gap: 8px; border: 1px dashed var(--kf-border-strong); border-radius: var(--kf-radius); padding: 7px 9px; background: var(--kf-surface-soft); flex-shrink: 0; }
.pp-job-tag { flex: 0 0 104px; display: flex; flex-direction: column; gap: 4px; font-size: 12px; min-width: 0; }
.pp-job-title { font-weight: 600; color: var(--kf-ink); white-space: nowrap; overflow: hidden; text-overflow: ellipsis; }
.pp-steps-row { display: flex; align-items: center; gap: 6px; flex-shrink: 0; }
.pp-mini-arrow { color: var(--kf-muted); font-size: 12px; flex-shrink: 0; }
.pp-step { width: 152px; flex: 0 0 152px; border: 1px solid var(--kf-border); border-left: 3px solid var(--kf-primary); border-radius: var(--kf-radius-sm); padding: 5px 8px; background: var(--kf-surface); min-width: 0; }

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
.job-pill.st-succeeded { background: var(--kf-success-bg); border-color: var(--kf-success-border); color: var(--kf-success-ink); }
.job-pill.st-failed { background: var(--kf-danger-bg); border-color: var(--kf-danger-border); color: var(--kf-danger-ink); }
.job-pill.st-waiting_approval, .job-pill.st-awaiting_approval { background: var(--kf-warn-bg); border-color: var(--kf-warn-border); color: var(--kf-warn-ink); }
.job-pill.st-running { background: var(--kf-info-bg); border-color: var(--kf-info-border); color: var(--kf-info-ink); }
</style>
