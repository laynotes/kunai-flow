export type Role = 'admin' | 'member' | 'viewer'
export type Status = 'queued' | 'running' | 'succeeded' | 'failed' | 'canceled'
export type TargetKind = 'local' | 'remote'
export type StepKind = 'shell' | 'ai_api_test' | 'remote_action' | 'health_check'

export interface Toolchain {
  jdk?: string
  node?: string
  maven?: string
}

export interface Step {
  name: string
  kind: StepKind
  target: TargetKind
  server?: string
  actionId?: string
  cmd?: string
  openapi?: string
  services?: string[]
}

export interface Pipeline {
  id: string
  projectId: string
  projectName: string
  name: string
  trigger: 'manual' | 'webhook'
  target: TargetKind
  server?: string
  toolchain: Toolchain
  steps: Step[]
  enabled: boolean
  webhookUrl?: string
}

export interface BuildStepState {
  name: string
  kind: StepKind
  status: Status
  durationMs: number
  exitCode?: number
  log: string[]
}

export interface Artifact {
  name: string
  path: string
  size: string
  sha256: string
}

export interface Build {
  id: string
  pipelineId: string
  pipelineName: string
  projectName: string
  commitSha: string
  branch: string
  status: Status
  triggerBy: string
  target: string
  startedAt: string
  finishedAt?: string
  steps: BuildStepState[]
  artifacts: Artifact[]
}

export interface TestCase {
  id: string
  suite: string
  name: string
  method: 'GET' | 'POST' | 'PUT' | 'DELETE'
  path: string
  expected: string
  aiGenerated: boolean
  lastStatus: 'passed' | 'failed'
  durationMs: number
  error?: string
}

export interface HealthDetail {
  services: { name: string; state: string }[]
  rootDiskUsedPct: number
  journal?: string
}

export interface Deployment {
  id: string
  buildId: string
  projectName: string
  environment: 'test' | 'staging' | 'prod'
  strategy: 'rolling' | 'blue-green' | 'canary'
  status: Status
  rollbackOf?: string
  deployedBy: string
  at: string
  health: HealthDetail
}

export interface TargetHost {
  id: string
  name: string
  kind: '本机' | 'SSH'
  host?: string
  port?: number
  mcpMode: '严格' | '标准' | '放开'
  online: boolean
  toolchain: { jdk: string; node: string; maven: string }
  actions: string[]
}

export interface Member {
  id: string
  name: string
  email: string
  role: Role
  joinedAt: string
}

export interface AuditEntry {
  ts: string
  actor: string
  action: string
  target: string
  result: 'ok' | 'denied' | 'failed'
  detail: string
}

export interface AlertRule {
  id: string
  name: string
  event: string
  channel: 'Webhook' | '邮件'
  enabled: boolean
}
