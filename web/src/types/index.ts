export type ScheduleKind = 'cron' | 'interval' | 'manual'
export type RunStatus = 'queued' | 'running' | 'succeeded' | 'failed' | 'timeout' | 'canceled'
export type TriggerKind = 'schedule' | 'manual'
export type AgentStatus = 'online' | 'offline'

export type Labels = Record<string, string>

export interface Job {
  id: string
  name: string
  description: string
  command: string
  scriptPath?: string | null
  workingDir: string | null
  agentIds: string[]
  scheduleKind: ScheduleKind
  scheduleExpr: string
  enabled: boolean
  maxConcurrency: number
  timeoutSecs: number
  labels: Labels
  createdAt: string
  updatedAt: string
}

export interface JobView extends Job {
  nextRunAt?: string | null
}

export interface JobSchedulePreview {
  enabled: boolean
  runTimes: string[]
}

export interface JobRun {
  id: string
  jobId: string
  jobName: string | null
  scriptCommit?: string | null
  agentId: string | null
  status: RunStatus
  trigger: TriggerKind
  attempt: number
  exitCode: number | null
  output: string | null
  error: string | null
  durationMs: number | null
  queuedAt: string
  startedAt: string | null
  finishedAt: string | null
  leaseExpiresAt: string | null
}

export interface Agent {
  id: string
  name: string
  hostname: string
  os: string
  arch: string
  version: string
  labels: Labels
  capacity: number
  status: AgentStatus
  lastHeartbeatAt: string
  registeredAt: string
}

export interface Page<T> {
  items: T[]
  total: number
  limit: number
  offset: number
}

export interface DashboardSummary {
  jobsTotal: number
  jobsEnabled: number
  agentsTotal: number
  agentsOnline: number
  runsToday: number
  runsSucceededToday: number
  runsFailedToday: number
  queuedRuns: number
  runningRuns: number
  successRate: number
}

export interface TriggerJobResponse {
  runId: string
}

export interface ScriptSummary {
  name: string
  size: number
  modifiedAt: string
}

export interface ScriptListResponse {
  dir: string
  items: ScriptSummary[]
  directories: string[]
  releaseEnabled?: boolean
  versionSource?: ScriptVersionSource | null
  releasedVersion?: GitVersion | null
  releasedScripts?: string[]
}

export interface GitVersion {
  id: string
  summary: string
  author: string
  committedAt: string
}

export interface Publication {
  commit: string
  publishedAt: string
}

export interface ScriptReleaseOverview {
  source: ScriptVersionSource
  branch: string | null
  versions: GitVersion[]
  publications: Publication[]
  pathChanges: Record<string, ScriptChangeKind>
  nextVersion?: string | null
}

export type ScriptVersionSource = 'git' | 'snapshot'
export type ScriptChangeKind = 'added' | 'modified' | 'deleted'

export interface ScriptChanges {
  paths: string[]
  changes?: { path: string; kind: ScriptChangeKind }[]
  revision?: string
}

export interface ScriptCommitRequest {
  paths: string[]
  message: string
  revision?: string
}

export interface ScriptDetail extends ScriptSummary {
  content: string
}

export interface UpdateScriptInput {
  content: string
}

export interface CreateJobInput {
  name: string
  description?: string
  command: string
  scriptPath?: string | null
  workingDir?: string | null
  agentIds?: string[]
  scheduleKind: ScheduleKind
  scheduleExpr: string
  enabled?: boolean
  maxConcurrency?: number
  timeoutSecs?: number
  labels?: Labels
}

export type UpdateJobInput = Partial<CreateJobInput>
