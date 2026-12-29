// 分支来源：本机（local）/ 远端 origin（remote）/ 默认分支（default）
export type BranchSource = 'local' | 'remote' | 'default' | string

export interface BranchItem {
  name: string
  source?: BranchSource
}

export interface BranchOption {
  label: string
  value: string
}

function branchLabel(name: string, sources: Set<string>): string {
  const local = sources.has('local')
  const remote = sources.has('remote')
  if (local && remote) return `${name}（本机 + origin/）`
  if (local) return `${name}（本机）`
  if (remote) return `origin/${name}`
  return name
}

/** 把 /projects/:id/branches 或 /git/branches 的响应转为下拉选项，label 标明本机 / origin 来源，value 仍是纯分支名 */
export function branchOptionsFrom(res: any): BranchOption[] {
  const items: BranchItem[] = Array.isArray(res?.branch_items)
    ? res.branch_items
    : (res?.branches || []).map((name: string) => ({ name, source: 'remote' }))
  const byName = new Map<string, Set<string>>()
  for (const it of items) {
    const name = String(it?.name || '').trim()
    if (!name) continue
    if (!byName.has(name)) byName.set(name, new Set())
    byName.get(name)!.add(it.source || 'default')
  }
  return [...byName.entries()].map(([name, sources]) => ({ label: branchLabel(name, sources), value: name }))
}
