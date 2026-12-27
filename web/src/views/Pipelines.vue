<script setup lang="ts">
import { computed, onMounted, onUnmounted, reactive, ref, watch } from 'vue'
import { useRoute, useRouter } from 'vue-router'
import { useDialog, useMessage } from 'naive-ui'
import KfContextMenu, { type CtxItem } from '@/components/KfContextMenu.vue'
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
function openFlowEditor(id?: string) { router.push(id ? `/flow-editor?id=${id}` : '/flow-editor?new=1') }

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

// 手动触发弹窗
const showRun = ref(false)
const runTarget = ref<any>(null)
const runBranch = ref('main')
const runBranchOpts = ref<{ label: string; value: string }[]>([])
const runLoadingBranches = ref(false)
const runParams = ref<{ key: string; value: string }[]>([])
const running = ref(false)
async function openRun(p: any, prefillBranch?: string, prefillParams?: Record<string, string>) {
  runTarget.value = p
  runBranch.value = prefillBranch || projects.value.find((x: any) => x.id === p.project_id)?.default_branch || 'main'
  runBranchOpts.value = [{ label: runBranch.value, value: runBranch.value }]
  runParams.value = prefillParams ? Object.entries(prefillParams).map(([k, v]) => ({ key: k, value: String(v) })) : []
  showRun.value = true
  runLoadingBranches.value = true
  try {
    const r = await api.get(`/projects/${p.project_id}/branches`)
    runBranchOpts.value = (r.branches || []).map((b: string) => ({ label: b, value: b }))
  } catch { /* fallback text */ } finally { runLoadingBranches.value = false }
}
async function rerunBuild(p: any, b: any) {
  try {
    const d = await api.get(`/builds/${b.id}`)
    await openRun(p, d.build.branch, d.build.params || {})
  } catch (e) { message.error(errMsg(e)) }
}
function addExampleParam() {
  if (runParams.value.some(p => p.key.trim().toUpperCase() === 'ENV')) { message.info('已有 ENV 参数'); return }
  runParams.value.push({ key: 'ENV', value: 'test' })
}
async function doRun() {
  const params: Record<string, string> = {}
  for (const p of runParams.value) {
    const k = p.key.trim()
    if (!k) continue
    if (k in params) { message.warning(`参数名「${k}」重复`); return }
    params[k] = p.value
  }
  running.value = true
  try {
    const r = await api.post(`/pipelines/${runTarget.value.id}/run`, { branch: runBranch.value.trim() || undefined, params })
    showRun.value = false
    message.success(`已在分支 ${runBranch.value} 触发构建`)
    router.push(`/builds?id=${r.build_id}`)
  } catch (e) { message.error(errMsg(e)) } finally { running.value = false }
}
</script>

<template>
  <div class="kf-page">
    <div class="kf-head">
      <div>
        <h1 class="kf-title">任务区 <n-tag size="small" :bordered="false" type="info" style="vertical-align:middle">{{ projects.length }} 个项目 · {{ pipelines.length }} 条工作流</n-tag></h1>
        <div class="kf-sub">左侧项目树管理 · 点击项目看概览 · 点击工作流看配置与打包历史 · 悬停显示快捷操作，右键也可管理</div>
      </div>
      <div class="kf-flex" style="gap:8px">
        <span class="kf-muted" :title="loadError || undefined" :style="loadError ? 'color:#dc2626' : ''">{{ loadError ? '更新失败，稍后自动重试' : updatedText }}</span>
        <n-button size="small" :loading="refreshing" @click="refreshNow">刷新</n-button>
      </div>
    </div>

    <n-empty v-if="!projects.length" description="还没有项目，先创建一个项目再添加工作流" style="margin:60px 0">
      <template #extra><n-button type="primary" @click="openProjectModal()">新建项目</n-button></template>
    </n-empty>

    <div v-else class="pipe-layout">
      <!-- 左侧项目树 -->
      <aside class="tree-panel">
        <div class="tree-hd">
          <div class="kf-flex" style="justify-content:space-between">
            <b>项目树</b>
            <n-button size="tiny" secondary type="primary" @click="openProjectModal()">+ 新建项目</n-button>
          </div>
          <n-input ref="searchRef" v-model:value="treeKw" clearable placeholder="搜索项目 / 工作流（按 / 聚焦）" size="small"
            @keydown.esc="treeKw = ''" @keydown.enter="onSearchEnter" />
        </div>
        <div class="tree-list" @contextmenu.self.prevent="showCtx($event, 'blank')">
          <div v-for="g in treeProjects" :key="g.project.id" class="p-node">
            <div class="p-row" :class="{ active: selection.kind === 'project' && selection.id === g.project.id }"
              tabindex="0" role="button" @click="selectProject(g.project.id)" @keydown.enter="selectProject(g.project.id)"
              @keydown.space.prevent="selectProject(g.project.id)" @contextmenu="showCtx($event, 'project', g.project)">
              <span class="pg-arrow" @click.stop="toggleCollapse(g.project.id)">{{ isCollapsed(g.project.id) ? '▸' : '▾' }}</span>
              <span class="p-name"><template v-for="(part, i) in hlParts(g.project.name)" :key="i"><mark v-if="part.hit" class="hl">{{ part.t }}</mark><template v-else>{{ part.t }}</template></template></span>
              <span class="mini">{{ g.pipelines.length }} 条</span>
              <span class="row-actions">
                <button class="row-act" title="新建工作流" @click.stop="openNewInProject(g.project)">＋</button>
                <button class="row-act" title="更多操作" @click="openCtxAt($event, 'project', g.project)">⋯</button>
              </span>
            </div>
            <div v-if="!isCollapsed(g.project.id)" class="w-list">
              <template v-for="pl in g.pipelines" :key="pl.id">
                <div class="w-row"
                  :class="{ active: selection.kind === 'workflow' && selection.id === pl.id }"
                  tabindex="0" role="button" @click="selectWorkflow(pl.id, g.project.id)"
                  @keydown.enter="selectWorkflow(pl.id, g.project.id)" @keydown.space.prevent="selectWorkflow(pl.id, g.project.id)"
                  @contextmenu="showCtx($event, 'workflow', pl)">
                  <span v-if="workflowJobs(pl).length > 1" class="wf-arrow" @click.stop="toggleWfCollapse(pl.id)">{{ isWfCollapsed(pl.id) ? '▸' : '▾' }}</span>
                  <span v-else class="wf-arrow"></span>
                  <span class="dot" :class="statusDot(pl.id)"></span>
                  <span class="w-title"><template v-for="(part, i) in hlParts(pl.name)" :key="i"><mark v-if="part.hit" class="hl">{{ part.t }}</mark><template v-else>{{ part.t }}</template></template></span>
                  <span v-if="workflowJobs(pl).length > 1" class="mini">{{ workflowJobs(pl).length }} 任务</span>
                  <span v-else class="mini">{{ pl.target_kind === 'local' ? '本机' : pl.target_kind === 'docker' ? 'Docker' : pl.target_kind === 'ssh' ? 'SSH 服务器' : '异机' }}</span>
                  <span class="row-actions">
                    <button class="row-act" title="手动触发" @click.stop="openRun(pl)">▶</button>
                    <button class="row-act" title="更多操作" @click="openCtxAt($event, 'workflow', pl)">⋯</button>
                  </span>
                </div>
                <div v-if="workflowJobs(pl).length > 1 && !isWfCollapsed(pl.id)" class="job-list">
                  <div v-for="j in workflowJobs(pl)" :key="j.key" class="job-row" tabindex="0" role="button"
                    @click="openJob(pl, j, g.project.id)" @keydown.enter="openJob(pl, j, g.project.id)" @contextmenu="showCtx($event, 'workflow', pl)">
                    <span class="dot" :class="jobDot(jobStatus(pl, j))"></span>
                    <span class="w-title">{{ j.name }}</span>
                    <span class="mini">{{ j.target === 'ssh' ? (j.server || 'SSH') : j.target === 'docker' ? 'Docker' : '本机' }}</span>
                  </div>
                </div>
              </template>
              <div v-if="!g.pipelines.length" class="kf-muted" style="padding:6px 10px;font-size:11px">还没有工作流，<span class="link" tabindex="0" role="button" @click="openNewInProject(g.project)" @keydown.enter="openNewInProject(g.project)">+ 新建工作流</span></div>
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
            <n-card size="small" class="kpi-link" @click="router.push('/builds')"><div class="kpi-lb">累计构建</div><div class="kpi-vl">{{ projectStats(selectedProject).total }}</div><div class="kpi-ft">成功 {{ projectStats(selectedProject).succ }} · 失败 {{ projectStats(selectedProject).total - projectStats(selectedProject).succ }}</div></n-card>
            <n-card size="small"><div class="kpi-lb">构建成功率</div><div class="kpi-vl" :style="{ color: (projectStats(selectedProject).rate ?? 0) >= 80 ? '#15803d' : '#b45309' }">{{ projectStats(selectedProject).rate === null ? '—' : projectStats(selectedProject).rate + '%' }}</div><div class="kpi-ft">仅统计已结束构建</div></n-card>
            <n-card size="small" class="kpi-link" @click="openBuild(projectStats(selectedProject).last?.id)"><div class="kpi-lb">最近一次构建</div><div class="kpi-vl" style="font-size:16px;padding-top:5px">{{ projectStats(selectedProject).last ? `${durationText(projectStats(selectedProject).last)} · ${buildStatusMap[projectStats(selectedProject).last.status]?.label || projectStats(selectedProject).last.status}` : '—' }}</div><div class="kpi-ft">{{ projectStats(selectedProject).last ? '#' + projectStats(selectedProject).last.id.slice(0, 8) : '尚未触发' }}</div></n-card>
            <n-card size="small"><div class="kpi-lb">部署环境</div><div class="kpi-vl">{{ envsOf(selectedProject.id).length }}</div><div class="kpi-ft">{{ envsOf(selectedProject.id).map((e: any) => e.name).join(' / ') || '未配置' }}</div></n-card>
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
                <div v-for="e in envsOf(selectedProject.id)" :key="e.id" class="kf-flex" style="justify-content:space-between;padding:5px 0;border-bottom:1px dashed #eef2f7">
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

          <div class="kpi-grid">
            <n-card size="small" class="kpi-link" @click="openBuild(workflowStats(selectedWorkflow).last?.id)"><div class="kpi-lb">最近状态</div><div class="kpi-vl" style="font-size:17px;padding-top:4px">
              <n-tag v-if="workflowStats(selectedWorkflow).last" size="small" :bordered="false" :type="buildStatusMap[workflowStats(selectedWorkflow).last.status]?.type || 'info'">{{ buildStatusMap[workflowStats(selectedWorkflow).last.status]?.label || workflowStats(selectedWorkflow).last.status }}</n-tag>
              <span v-else class="kf-muted">未运行</span></div>
              <div class="kpi-ft">{{ workflowStats(selectedWorkflow).last ? '# ' + workflowStats(selectedWorkflow).last.id.slice(0, 8) + ' · ' + durationText(workflowStats(selectedWorkflow).last) : '尚未触发' }}</div></n-card>
            <n-card size="small"><div class="kpi-lb">工作流状态</div><div class="kpi-vl" style="font-size:17px;padding-top:4px"><n-tag size="small" :bordered="false" :type="selectedWorkflow.enabled ? 'success' : 'gray'">{{ selectedWorkflow.enabled ? '启用' : '停用' }}</n-tag></div><div class="kpi-ft">{{ selectedWorkflow.trigger_kind === 'webhook' ? 'Webhook' : selectedWorkflow.trigger_kind === 'cron' ? 'Cron 定时' : '手动触发' }}</div></n-card>
            <n-card size="small"><div class="kpi-lb">执行位置</div><div class="kpi-vl" style="font-size:17px;padding-top:4px">{{ selectedWorkflow.target_kind === 'local' ? '本机' : selectedWorkflow.target_kind === 'docker' ? 'Docker' : selectedWorkflow.target_kind === 'ssh' ? 'SSH 服务器' : '异机' }}</div><div class="kpi-ft">{{ Object.entries(selectedWorkflow.toolchain || {}).filter(([, v]) => v).map(([k, v]) => `${k.toUpperCase()} ${v}`).join(' · ') || '不限工具链' }}</div></n-card>
            <n-card size="small"><div class="kpi-lb">制品路径</div><div class="kpi-vl kf-mono" style="font-size:15px;padding-top:6px">{{ (selectedWorkflow.artifacts || []).join(', ') || '—' }}</div><div class="kpi-ft">工作流成功率 {{ workflowStats(selectedWorkflow).rate === null ? '—' : workflowStats(selectedWorkflow).rate + '%' }}</div></n-card>
          </div>

          <n-card size="small" class="d-card">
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

          <n-card size="small" class="d-card">
            <template #header><b>{{ workflowJobs(selectedWorkflow).length > 1 ? '编排预览（多任务并行 · ' + workflowJobs(selectedWorkflow).length + ' 个任务）' : 'DAG 编排预览（' + (selectedWorkflow.steps || []).length + ' 个节点）' }}</b></template>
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
                      <div class="pp-step" :style="{ borderLeftColor: NODE_KINDS[s.kind]?.color || '#2563eb' }">
                        <div class="fn-kind" :style="{ color: NODE_KINDS[s.kind]?.color || '#64748b' }">{{ NODE_KINDS[s.kind]?.label || s.kind }}</div>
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
                  <div v-for="(s, si) in col" :key="si" class="flow-node" :style="{ borderLeftColor: NODE_KINDS[s.kind]?.color || '#2563eb' }">
                    <div class="fn-kind" :style="{ color: NODE_KINDS[s.kind]?.color || '#64748b' }">{{ NODE_KINDS[s.kind]?.label || s.kind }}<span v-if="s.if_expr" style="color:#7c3aed"> · if</span></div>
                    <div class="fn-name">{{ s.name }}</div>
                    <div class="fn-cmd kf-mono">{{ stepSummary(s) }}</div>
                  </div>
                </div>
                <div v-if="ci < flowColumns(selectedWorkflow).length - 1" class="flow-arrow">→</div>
              </template>
              <span v-if="!flowColumns(selectedWorkflow).length" class="kf-muted">暂无步骤</span>
            </div>
          </n-card>

          <n-card size="small" class="d-card">
            <template #header><div class="kf-flex" style="justify-content:space-between;width:100%"><b>{{ workflowJobs(selectedWorkflow).length > 1 ? '最近运行（每次执行含 ' + workflowJobs(selectedWorkflow).length + ' 个任务）' : '最近打包历史' }}</b><n-button size="tiny" text type="primary" @click="router.push('/builds')">全部构建记录 →</n-button></div></template>
            <template v-if="workflowJobs(selectedWorkflow).length > 1">
              <div v-if="workflowRuns(selectedWorkflow).length">
                <div v-for="r in workflowRuns(selectedWorkflow)" :key="r.id" class="wf-run-row" @click="router.push('/runs/' + r.id)">
                  <n-tag size="tiny" :bordered="false" :type="buildStatusMap[r.status]?.type || 'info'">{{ buildStatusMap[r.status]?.label || r.status }}</n-tag>
                  <span class="kf-mono hist-id">#{{ r.id.slice(0, 8) }}</span>
                  <span class="wf-run-jobs">
                    <span v-for="j in r.jobs" :key="j.id" class="job-pill">
                      {{ j.job_name || j.job_key }}
                      <span class="kf-muted">{{ buildStatusMap[j.status]?.label || j.status }}</span>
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

    <n-modal v-model:show="showRun" style="width:580px">
      <n-card :title="`手动触发构建 · ${runTarget?.name || ''}`" :bordered="false" size="small">
        <n-form label-width="90" size="small">
          <n-form-item label="构建分支"><n-select v-model:value="runBranch" :options="runBranchOpts" :loading="runLoadingBranches" filterable tag placeholder="main" /></n-form-item>
          <n-form-item label="构建参数">
            <div style="width:100%">
              <div class="kf-flex" style="margin-bottom:8px">
                <n-button size="tiny" dashed @click="runParams.push({ key: '', value: '' })">+ 参数</n-button>
                <n-button size="tiny" text type="primary" @click="addExampleParam">示例 ENV=test（配合 if 条件分支）</n-button>
              </div>
              <div v-for="(p, i) in runParams" :key="i" class="kf-flex" style="margin-bottom:6px">
                <n-input v-model:value="p.key" placeholder="参数名" size="small" style="width:200px" />
                <n-input v-model:value="p.value" placeholder="值" size="small" style="flex:1" />
                <n-button size="small" quaternary @click="runParams.splice(i, 1)">×</n-button>
              </div>
            </div>
          </n-form-item>
        </n-form>
        <template #footer><div class="kf-flex" style="justify-content:flex-end">
          <n-button size="small" @click="showRun = false">取消</n-button>
          <n-button size="small" type="primary" :loading="running" @click="doRun">开始构建</n-button>
        </div></template>
      </n-card>
    </n-modal>
  </div>
</template>

<style scoped>
.pipe-layout { display: flex; gap: 14px; align-items: flex-start; min-height: 640px; }
.tree-panel { width: 262px; flex: 0 0 262px; background: #fff; border: 1px solid #e2e8f0; border-radius: 12px; overflow: hidden; }
.tree-hd { padding: 12px 13px; border-bottom: 1px solid #e2e8f0; display: flex; flex-direction: column; gap: 9px; }
.tree-list { padding: 8px; max-height: calc(100vh - 220px); min-height: 420px; overflow: auto; }
.p-node { margin-bottom: 4px; }
.p-row { display: flex; align-items: center; gap: 7px; padding: 8px 9px; border-radius: 7px; cursor: pointer; user-select: none; }
.p-row:hover { background: #f1f5f9; }
.p-row.active { background: #eff6ff; color: #1d4ed8; font-weight: 700; }
.pg-arrow { font-size: 12px; color: #94a3b8; width: 14px; text-align: center; }
.p-name { flex: 1; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
.mini { font-size: 10px; padding: 1px 6px; border-radius: 4px; background: #f1f5f9; color: #64748b; font-weight: 500; }
.row-actions { display: flex; gap: 2px; flex: 0 0 auto; opacity: 0; transition: opacity .12s; }
.p-row:hover .row-actions, .w-row:hover .row-actions, .row-actions:focus-within { opacity: 1; }
.row-act { border: 0; background: transparent; cursor: pointer; padding: 0 3px; font-size: 12px; line-height: 18px; color: #64748b; border-radius: 4px; }
.row-act:hover { background: #e2e8f0; color: #1d4ed8; }
.hl { background: #fef08a; color: inherit; padding: 0 1px; border-radius: 2px; }
.p-row:focus-visible, .w-row:focus-visible, .link:focus-visible, .hist-id:focus-visible, .row-act:focus-visible { outline: 2px solid #93c5fd; outline-offset: 1px; }
@media (hover: none) { .row-actions { opacity: 1; } }
.w-list { margin: 2px 0 4px 18px; }
.job-list { margin: 2px 0 6px 20px; border-left: 1px dashed #e2e8f0; padding-left: 4px; }
.job-row { display: flex; align-items: center; gap: 7px; padding: 5px 8px; border-radius: 7px; cursor: pointer; color: #64748b; font-size: 12px; }
.job-row:hover { background: #f1f5f9; }
.wf-arrow { width: 12px; flex: 0 0 12px; font-size: 11px; color: #94a3b8; text-align: center; }
.w-row { display: flex; align-items: center; gap: 7px; padding: 7px 9px; border-radius: 7px; cursor: pointer; margin: 2px 0; color: #475569; }
.w-row:hover { background: #f1f5f9; }
.w-row.active { background: #eff6ff; color: #1d4ed8; font-weight: 600; }
.dot { width: 7px; height: 7px; border-radius: 50%; flex: 0 0 7px; background: #cbd5e1; }
.dot.ok { background: #16a34a; } .dot.bad { background: #dc2626; } .dot.wait { background: #f59e0b; }
.dot.run { background: #2563eb; animation: dotpulse 1.5s infinite; }
.dot.queue { background: #94a3b8; }
.dot.idle { background: #cbd5e1; }
@keyframes dotpulse { 0% { box-shadow: 0 0 0 0 rgba(37,99,235,.45); } 100% { box-shadow: 0 0 0 5px rgba(37,99,235,0); } }
.w-title { flex: 1; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; font-size: 12px; }
.detail-panel { flex: 1; min-width: 0; }
.d-head { display: flex; align-items: flex-start; justify-content: space-between; gap: 14px; margin-bottom: 14px; flex-wrap: wrap; }
.d-title { margin: 0 0 6px; font-size: 20px; font-weight: 700; display: flex; align-items: center; gap: 8px; flex-wrap: wrap; }
.d-sub { display: flex; align-items: center; gap: 8px; flex-wrap: wrap; font-size: 12px; color: #64748b; }
.kpi-grid { display: grid; grid-template-columns: repeat(4, 1fr); gap: 12px; margin-bottom: 14px; }
.kpi-lb { font-size: 11px; color: #64748b; margin-bottom: 6px; }
.kpi-vl { font-size: 22px; font-weight: 700; line-height: 1.2; }
.kpi-ft { font-size: 11px; color: #64748b; margin-top: 6px; }
.kpi-link { cursor: pointer; }
.kpi-link:hover { border-color: #93c5fd; }
.d-card { margin-bottom: 14px; }
.two-col { display: grid; grid-template-columns: 1.3fr 1fr; gap: 14px; }
.kv { display: grid; grid-template-columns: 96px 1fr; row-gap: 9px; column-gap: 10px; font-size: 12px; align-items: center; }
.kv .k { color: #64748b; } .kv .v { word-break: break-all; }
.link { color: #2563eb; cursor: pointer; font-weight: 600; } .link:hover { text-decoration: underline; }
.row-ops { display: inline-flex; gap: 10px; align-items: center; }
.flow-chain { display: flex; align-items: center; overflow-x: auto; padding: 4px 0; }
.flow-col { display: flex; flex-direction: column; gap: 4px; flex-shrink: 0; }
.flow-col.parallel { border: 1px dashed #93c5fd; background: #eff6ff66; border-radius: 8px; padding: 4px; }
.col-parallel-tag { font-size: 10px; font-weight: 600; color: #2563eb; text-align: center; }
.flow-node { width: 160px; border: 1px solid #e2e8f0; border-left: 3px solid #2563eb; border-radius: 7px; padding: 5px 8px; background: #fff; }
.fn-kind { font-size: 10px; font-weight: 600; line-height: 1.4; }
.fn-name { font-weight: 600; font-size: 12px; line-height: 1.4; white-space: nowrap; overflow: hidden; text-overflow: ellipsis; }
.fn-cmd { font-size: 10px; line-height: 1.4; color: #64748b; white-space: nowrap; overflow: hidden; text-overflow: ellipsis; }
.flow-arrow { padding: 0 6px; color: #94a3b8; flex-shrink: 0; }
.hist-list { margin-top: 4px; overflow-x: auto; }
.hist-row { display: grid; grid-template-columns: 54px 78px 80px 52px 110px 1fr 34px 34px; min-width: 660px; align-items: center; gap: 8px; font-size: 12px; padding: 6px 0; border-top: 1px dashed #eef2f7; }
.hist-row > span { white-space: nowrap; }
.hist-row:first-child { border-top: none; }
.run-list { display: flex; flex-direction: column; }
.run-block { border-top: 1px dashed #eef2f7; }
.run-block:first-child { border-top: none; }
.run-row { display: flex; align-items: center; gap: 10px; padding: 7px 0; cursor: pointer; font-size: 12px; }
.run-row:hover { background: #f8fafc; }
.run-wf { font-weight: 600; min-width: 110px; }
.run-plan { display: flex; align-items: stretch; gap: 10px; padding: 4px 0 12px; overflow-x: auto; }
.plan-node { display: flex; align-items: center; padding: 0 12px; border-radius: 8px; background: #f1f5f9; border: 1px solid #e2e8f0; font-weight: 600; font-size: 12px; white-space: nowrap; }
.plan-arrow { display: flex; align-items: center; color: #94a3b8; }
.plan-jobs { display: flex; gap: 10px; flex: 1; min-width: 0; }
.plan-job { flex: 1; min-width: 150px; border: 1px solid #e2e8f0; border-left: 3px solid #94a3b8; border-radius: 8px; padding: 8px 10px; cursor: pointer; background: #fff; }
.plan-job:hover { border-color: #93c5fd; }
.plan-job.st-succeeded { border-left-color: #16a34a; }
.plan-job.st-failed { border-left-color: #dc2626; }
.plan-job.st-running, .plan-job.st-waiting_approval { border-left-color: #2563eb; }
.plan-job-head { display: flex; justify-content: space-between; gap: 8px; align-items: center; margin-bottom: 4px; font-size: 12px; }
.plan-step { display: inline-block; padding: 0 5px; margin-left: 4px; border-radius: 6px; background: #f1f5f9; }
.plan-step.st-succeeded { color: #166534; background: #f0fdf4; }
.plan-step.st-failed { color: #b91c1c; background: #fef2f2; }
.hist-head { color: #64748b; font-size: 11px; padding: 2px 0 5px; }
.hist-id { cursor: pointer; color: #2563eb; } .hist-id:hover { text-decoration: underline; }
.hist-branch { overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
.hist-trigger { overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
@media (max-width: 1100px) { .kpi-grid { grid-template-columns: repeat(2, 1fr); } .two-col { grid-template-columns: 1fr; } }
.pp-chain { display: grid; grid-template-columns: auto auto minmax(0, 1fr) auto auto; align-items: center; gap: 10px; }
.pp-node { padding: 8px 12px; border-radius: 8px; background: #f1f5f9; border: 1px solid #e2e8f0; font-weight: 600; font-size: 12px; white-space: nowrap; }
.pp-arrow { color: #94a3b8; }
.pp-stages { display: flex; align-items: center; gap: 10px; min-width: 0; overflow-x: auto; }
.pp-stage { display: flex; flex-direction: column; gap: 8px; min-width: 260px; }
.pp-branch { display: flex; align-items: center; gap: 10px; border: 1px dashed #cbd5e1; border-radius: 10px; padding: 8px; background: #f8fafc; min-width: 0; }
.pp-job-tag { flex: 0 0 135px; display: flex; flex-direction: column; gap: 4px; font-size: 12px; }
.pp-job-title { font-weight: 600; }
.pp-steps-row { display: flex; align-items: center; gap: 6px; flex: 1; min-width: 0; overflow-x: auto; }
.pp-mini-arrow { color: #94a3b8; font-size: 12px; }
.pp-step { width: 180px; flex: 0 0 180px; border: 1px solid #e2e8f0; border-left: 3px solid #2563eb; border-radius: 7px; padding: 5px 8px; background: #fff; min-width: 0; }
.wf-run-row { display: flex; align-items: center; gap: 10px; padding: 8px 0; border-top: 1px dashed #eef2f7; font-size: 12px; cursor: pointer; flex-wrap: wrap; }
.wf-run-row:first-child { border-top: none; }
.wf-run-row:hover { background: #f8fafc; }
.wf-run-jobs { display: flex; flex-wrap: wrap; gap: 6px; flex: 1; min-width: 0; }
.job-pill { display: inline-flex; align-items: center; gap: 6px; padding: 2px 8px; border-radius: 8px; background: #f1f5f9; font-size: 11px; }
</style>
