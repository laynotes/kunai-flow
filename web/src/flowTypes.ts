import dagre from '@dagrejs/dagre'

export interface FlowStepModel {
  id: string
  name: string
  kind: string
  next: string[]
  if_expr: string
  timeout_secs: number | null
  retries: number
  continue_on_error: boolean
  position: { x: number; y: number }
  cmd: string
  action_id: string
  openapi: string
  base_url: string
  services: string
  script: string
  approvers: string[]
  server_id: string
  local: string
  remote_dir: string
  shell: string
  plugin_params: Record<string, any>
}

export const NODE_KINDS: Record<string, { label: string; color: string; bg: string }> = {
  shell: { label: 'Shell 命令', color: '#2563eb', bg: '#eff6ff' },
  deploy: { label: '部署脚本', color: '#7c3aed', bg: '#f5f3ff' },
  remote_action: { label: '探针插件 / 预授权动作', color: '#d97706', bg: '#fffbeb' },
  health_check: { label: '健康检查', color: '#059669', bg: '#ecfdf5' },
  run_tests: { label: 'API 用例测试', color: '#16a34a', bg: '#f0fdf4' },
  ai_api_test: { label: 'AI 接口测试', color: '#0891b2', bg: '#ecfeff' },
  ui_test: { label: 'UI 自动化', color: '#db2777', bg: '#fdf2f8' },
  approval: { label: '人工审批', color: '#c026d3', bg: '#fdf4ff' },
  upload: { label: 'SFTP/FTP 上传', color: '#ea580c', bg: '#fff7ed' }
}

export function uid() { return 'n_' + Math.random().toString(36).slice(2, 9) }

export function newStep(kind = 'shell'): FlowStepModel {
  const base: FlowStepModel = {
    id: uid(), name: '', kind, next: [], if_expr: '', timeout_secs: null, retries: 0, continue_on_error: false,
    position: { x: 120, y: 120 }, cmd: '', action_id: '', openapi: '', base_url: '', services: '', script: '', approvers: [], server_id: '', local: '', remote_dir: '', shell: '', plugin_params: {}
  }
  switch (kind) {
    case 'shell': base.name = 'Shell 命令'; base.cmd = 'echo hello'; break
    case 'deploy': base.name = '部署脚本'; base.cmd = 'bash deploy.sh'; break
    case 'health_check': base.name = '健康检查'; base.base_url = 'http://127.0.0.1:8080/health'; break
    case 'run_tests': base.name = '运行 API 用例'; base.base_url = 'http://127.0.0.1:8080'; break
    case 'ai_api_test': base.name = 'AI 生成测试'; base.openapi = 'openapi.json'; base.base_url = 'http://127.0.0.1:8080'; break
    case 'remote_action': base.name = '远端预授权动作'; break
    case 'approval': base.name = '人工审批确认'; base.timeout_secs = 86400; break
    case 'ui_test': base.name = 'UI 自动化'; base.script = 'tests/smoke.spec.ts'; break
    case 'upload': base.name = '上传构建产物'; base.local = '*.tar.gz'; break
  }
  return base
}

export function fromBackendSteps(raw: any[]): FlowStepModel[] {
  const list = raw || []
  const mapped: FlowStepModel[] = list.map((s: any, i: number) => ({
    id: s.id || `n${i}`,
    name: s.name || '步骤',
    kind: s.kind || 'shell',
    next: Array.isArray(s.next) ? s.next.map(String) : [],
    if_expr: s.if_expr || s.if || s.condition || '',
    timeout_secs: s.timeout_secs ?? s.timeout ?? null,
    retries: s.retries || 0,
    continue_on_error: !!(s.continue_on_error ?? s.continueOnError),
    position: s.position && typeof s.position.x === 'number' ? { x: s.position.x, y: s.position.y } : { x: 0, y: 0 },
    cmd: s.cmd || '',
    action_id: s.action_id || '',
    openapi: s.openapi || '',
    base_url: s.base_url || '',
    services: Array.isArray(s.services) ? s.services.join(',') : (s.services || ''),
    script: s.script || '',
    approvers: Array.isArray(s.approvers) ? s.approvers.map(String) : [],
    server_id: s.server_id || '',
    local: s.local || '',
    remote_dir: s.remote_dir || '',
    shell: s.shell || '',
    plugin_params: s.plugin_params && typeof s.plugin_params === 'object' ? { ...s.plugin_params } : {}
  }))
  // 旧数据无显式 next：处理 legacy group 并行组或线性串联
  if (list.every((s: any) => s.next === undefined || s.next === null)) {
    const waves: number[][] = []
    let i = 0
    while (i < list.length) {
      const g = (list[i].group || '').trim()
      const wave: number[] = []
      if (g) { while (i < list.length && (list[i].group || '').trim() === g) { wave.push(i); i++ } }
      else { wave.push(i); i++ }
      waves.push(wave)
    }
    for (let w = 0; w < waves.length - 1; w++) {
      for (const idx of waves[w]) mapped[idx].next = waves[w + 1].map(j => mapped[j].id)
    }
  }
  return mapped
}

export function toBackendSteps(steps: FlowStepModel[]) {
  return steps.map(s => {
    const o: any = {
      id: s.id, name: s.name, kind: s.kind, next: [...(s.next || [])],
      position: { x: Math.round(s.position.x), y: Math.round(s.position.y) }
    }
    if (s.if_expr && s.if_expr.trim()) o.if_expr = s.if_expr.trim()
    if (s.timeout_secs && s.timeout_secs > 0) o.timeout_secs = s.timeout_secs
    if (s.retries && s.retries > 0) o.retries = s.retries
    if (s.continue_on_error) o.continue_on_error = true
    if (s.cmd) o.cmd = s.cmd
    if (s.action_id) o.action_id = s.action_id
    if (s.openapi) o.openapi = s.openapi
    if (s.base_url) o.base_url = s.base_url
    if (s.services && s.services.trim()) o.services = s.services.split(',').map(x => x.trim()).filter(Boolean)
    if (s.script) o.script = s.script
    if (s.approvers?.length) o.approvers = [...s.approvers]
    if (s.server_id) o.server_id = s.server_id
    if (s.local) o.local = s.local
    if (s.remote_dir) o.remote_dir = s.remote_dir
    if (s.shell) o.shell = s.shell
    if (s.plugin_params && Object.keys(s.plugin_params).length) o.plugin_params = { ...s.plugin_params }
    return o
  })
}

export function autoLayout(steps: FlowStepModel[]): FlowStepModel[] {
  const g = new dagre.graphlib.Graph()
  g.setGraph({ rankdir: 'LR', nodesep: 36, ranksep: 90, marginx: 40, marginy: 40 })
  g.setDefaultEdgeLabel(() => ({}))
  for (const s of steps) {
    g.setNode(s.id, { width: 230, height: 110 })
  }
  for (const s of steps) {
    for (const n of s.next || []) if (steps.some(x => x.id === n) && n !== s.id) g.setEdge(s.id, n)
  }
  dagre.layout(g)
  return steps.map(s => {
    const pos = g.node(s.id)
    return { ...s, position: { x: pos.x - 115, y: pos.y - 55 } }
  })
}

export function hasCycle(steps: FlowStepModel[]): boolean {
  const map = new Map(steps.map(s => [s.id, s]))
  const visited = new Set<string>()
  const stack = new Set<string>()
  const dfs = (id: string): boolean => {
    if (stack.has(id)) return true
    if (visited.has(id)) return false
    visited.add(id); stack.add(id)
    const cur = map.get(id)
    for (const nx of cur?.next || []) if (map.has(nx) && dfs(nx)) return true
    stack.delete(id)
    return false
  }
  for (const s of steps) if (dfs(s.id)) return true
  return false
}
