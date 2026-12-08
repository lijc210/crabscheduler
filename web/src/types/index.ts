export type ScheduleKind = 'cron' | 'interval' | 'manual'
export type JobExecutionMode = 'random_one' | 'all'
export type RunStatus = 'queued' | 'running' | 'succeeded' | 'failed' | 'timeout' | 'canceled'
export type TriggerKind = 'schedule' | 'manual'
export type AgentStatus = 'online' | 'offline'

export type Labels = Record<string, string>

export interface JobExecution {
  runtimeId: string | null
  args: string[]
  env: Record<string, string>
}

export interface ExecutionRuntimeOption {
  id: string
  name: string
}

export interface ExecutionRuntime extends ExecutionRuntimeOption {
  program: string
  args: string[]
  env: Record<string, string>
}

export type NotificationEvent = 'started' | 'succeeded' | 'failed'
export type RetryBackoff = 'fixed' | 'exponential'

export interface JobRetryPolicy {
  /** Total attempts including the first one. */
  maxAttempts: number
  delaySecs: number
  backoff: RetryBackoff
}

/** One callback destination and the events that trigger it. */
export interface NotificationTarget {
  webhookId: string
  events: NotificationEvent[]
}

/** Notifications of a task or workflow: several destinations at once. */
export interface JobNotification {
  webhooks: NotificationTarget[]
}

/** Default notifications prefilled in the new-entry forms. */
export interface WebhookDefaults {
  webhooks: NotificationTarget[]
}

export interface WebhookOption {
  id: string
  name: string
}

/** Encoding of a custom webhook body. Mirrors the server's BodyFormat. */
export type WebhookBodyFormat = 'json' | 'form' | 'text'

export interface Webhook extends WebhookOption {
  url: string
  /** Header values may reference the same placeholders as the body. */
  headers: Record<string, string>
  /** Body template; null keeps the built-in notification JSON. */
  body: string | null
  /** Encoding for `body`; null when no template is set. */
  contentType: WebhookBodyFormat | null
  enabled: boolean
}

/** Result of one callback attempt. Mirrors the server's WebhookDeliveryOutcome. */
export type WebhookDeliveryOutcome = 'succeeded' | 'failed' | 'exhausted' | 'skipped'

/** List row of a recorded callback delivery. */
export interface WebhookDelivery {
  id: number
  webhookId: string
  /** Name and URL as they were when the request was sent. */
  webhookName: string
  url: string
  event: string
  runId?: string
  /** 任务名（来自触发它的执行记录）；工作流与测试发送没有任务。 */
  jobName?: string
  outcome: WebhookDeliveryOutcome
  statusCode?: number
  error?: string
  attempts: number
  durationMs: number
  createdAt: string
}

/** One delivery with the exact request that was sent. */
export interface WebhookDeliveryDetail extends WebhookDelivery {
  contentType: string
  headers: Record<string, string>
  /** Rendered body: placeholders are already substituted. */
  body: string
  /** Event payload the template was rendered from. */
  payload: unknown
  /** Receiver response excerpt, truncated by the server. */
  response?: string
}

export interface Job {
  id: string
  name: string
  description: string
  command: string
  execution?: JobExecution | null
  notification?: JobNotification | null
  groupId?: string | null
  scriptPath?: string | null
  workingDir: string | null
  agentIds: string[]
  executionMode: JobExecutionMode
  scheduleKind: ScheduleKind
  scheduleExpr: string
  enabled: boolean
  /** 服务端自动停用的原因；手动启停时为 null 或缺失。 */
  disableReason?: 'consecutive_failures' | null
  resident: boolean
  retryPolicy?: JobRetryPolicy | null
  maxConcurrency: number
  timeoutSecs: number
  labels: Labels
  createdAt: string
  updatedAt: string
}

export interface JobView extends Job {
  groupName?: string | null
  nextRunAt?: string | null
}

export interface JobGroup {
  id: string
  name: string
  sortOrder: number
  createdAt: string
  updatedAt: string
}

export interface JobGroupView extends JobGroup {
  jobCount: number
}

export interface Workflow {
  id: string
  name: string
  description: string
  scheduleKind: ScheduleKind
  scheduleExpr: string
  enabled: boolean
  /** 服务端自动停用的原因；手动启停时为 null 或缺失。 */
  disableReason?: 'consecutive_failures' | null
  notification: JobNotification | null
  steps: WorkflowStep[]
  createdAt: string
  updatedAt: string
}

export interface WorkflowStep {
  id: string
  name: string
  description: string
  command: string
  scriptPath: string | null
  workingDir: string | null
  executionMode: JobExecutionMode
  maxConcurrency: number
  timeoutSecs: number
  labels: Labels
  /** 候选节点 ID：留空表示所有满足匹配标签的节点；与标签同时设置时须同时满足。 */
  agentIds: string[]
  execution: JobExecution | null
  retryPolicy?: JobRetryPolicy | null
  /** 前置步骤 ID：全部成功后才排入本步骤；为空表示入口步骤。 */
  dependsOn: string[]
}

export interface WorkflowView extends Workflow {
  nextRunAt?: string | null
}

export type WorkflowRunStatus = 'queued' | 'running' | 'succeeded' | 'failed' | 'canceled'

export interface WorkflowRunStep {
  id: string
  jobId: string
  jobName: string
  position: number
  status: 'waiting' | 'queued' | 'running' | 'succeeded' | 'failed' | 'skipped'
  jobRun: JobRun | null
  /** 本次运行内前置步骤的运行步骤 ID。 */
  dependsOn: string[]
}

export interface WorkflowRun {
  id: string
  workflowId: string
  workflowName: string | null
  status: WorkflowRunStatus
  trigger: TriggerKind
  queuedAt: string
  startedAt: string | null
  finishedAt: string | null
  steps: WorkflowRunStep[]
}

export interface SaveWorkflowInput {
  name: string
  description: string
  scheduleKind: ScheduleKind
  scheduleExpr: string
  enabled: boolean
  notification: JobNotification | null
  steps: Array<Omit<WorkflowStep, 'id'> & { id?: string }>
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
  targetAgentId: string | null
  status: RunStatus
  trigger: TriggerKind
  attempt: number
  exitCode: number | null
  output: string | null
  stderr: string | null
  error: string | null
  durationMs: number | null
  queuedAt: string
  retryAt?: string | null
  startedAt: string | null
  finishedAt: string | null
  leaseExpiresAt: string | null
}

/** One live output line of a running execution. */
export interface RunLogEntry {
  seq: number
  at: string
  stream: 'stdout' | 'stderr'
  text: string
}

export interface RunLogPage {
  entries: RunLogEntry[]
  latestSeq: number
  /** Lowest retained sequence; a larger cursor means lines were overwritten. */
  oldestSeq: number
  /** False once the run ended, when the server discards the buffer. */
  running: boolean
  /** Lines the executor dropped because nobody read them in time. */
  dropped: number
}

export interface ConsoleIdentity {
  username: string
  isAdmin: boolean
  canWrite: boolean
  devMode?: boolean
}

export interface ConsoleUser {
  username: string
  enabled: boolean
  canWrite: boolean
  workspaceIds: string[]
  agentIds: string[]
  agentLabels: AgentLabelGrant[]
}

export interface AgentLabelGrant {
  key: string
  value: string
}

export interface AgentAccessOptions {
  agents: { id: string; name: string; hostname: string }[]
  labels: AgentLabelGrant[]
}

export interface Agent {
  id: string
  name: string
  hostname: string
  os: string
  arch: string
  version: string
  protocolVersion: number
  labels: Labels
  label: string
  capacity: number
  status: AgentStatus
  acceptsTasks: boolean
  lastHeartbeatAt: string
  onlineSince: string
  registeredAt: string
}

export type AgentReleaseStatus = 'ready' | 'not_ready' | 'failed' | 'unsupported'

export interface AgentOverview extends Agent {
  runningCount: number
  capacityOverride: number | null
  scriptRelease: {
    versionId: string
    status: AgentReleaseStatus
    reportedAt: string | null
    /** 最近一次安装失败的原因，仅 status 为 failed 时有值。 */
    error?: string | null
  } | null
  localScriptRelease: { versionId: string; publishedAt: string; summary: string } | null
  /** 节点上报的 Agent 协议版本低于服务端要求，需要升级。 */
  protocolOutdated: boolean
}

export interface AgentHeartbeatPolicy {
  pollIntervalSecs: number
  checkIntervalSecs: number
  offlineAfterSecs: number
}

export type AgentLogLevel = 'error' | 'warn' | 'info' | 'debug' | 'trace'

/** One line from the node's own runtime log, as reported by the agent. */
export interface AgentLogEntry {
  seq: number
  at: string
  level: AgentLogLevel
  target: string
  message: string
}

export interface AgentLogPage {
  entries: AgentLogEntry[]
  /** Highest sequence the server holds; resets when the agent restarts. */
  latestSeq: number
  /** Oldest retained sequence, used to detect lines that were overwritten. */
  oldestSeq: number
  /** When the server last received logs from this node. */
  receivedAt: string | null
}

/** A window of the control plane's own runtime log. */
/** This control-plane instance, listed the way execution nodes are. */
export interface ServerNodeOverview {
  name: string
  bind: string
  version: string
  startedAt: string
  /** Seconds since the process started, as measured by the server. */
  uptimeSecs: number
  workspaceCount: number
  onlineAgents: number
  totalAgents: number
  runningRuns: number
  queuedRuns: number
}

export interface ServerLogPage {
  entries: AgentLogEntry[]
  latestSeq: number
  oldestSeq: number
  /** When this server process started. */
  startedAt: string
  /** Listener address, shown so mixed-up instances are obvious. */
  bind: string
}

export interface RuntimeSettings {
  agentHeartbeat: AgentHeartbeatPolicy
  logCapture: LogCapturePolicy
  retention: RetentionPolicy
  /** 任务或工作流连续失败多少个批次后自动停用；0 表示关闭。 */
  autoDisableAfterFailures: number
  updatedAt: string | null
}

export interface RetentionPolicy {
  runRetentionDays: number
  scriptReleaseRetentionCount: number
  agentReleaseRetentionCount: number
}

export interface LogCapturePolicy {
  headLines: number
  tailLines: number
  maxStreamKiB: number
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
  runsCount: number
  runsSucceeded: number
  runsFailed: number
  runsTimeout: number
  runsQueued: number
  runsRunning: number
  runsCanceled: number
  successRate: number
  slowTasks: DashboardSlowTask[]
}

export interface DashboardSlowTask {
  jobName: string
  averageDurationMs: number
  maxDurationMs: number
  runs: number
}

export interface TriggerJobResponse {
  runId: string
  runIds: string[]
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
  releasedFiles?: string[]
  /** Files removed by the global hide rules. */
  hiddenCount?: number
}

export interface ScriptFilters {
  hidePatterns: string[]
  updatedAt: string | null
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
  execution?: JobExecution | null
  notification?: JobNotification | null
  groupId?: string | null
  groupName?: string | null
  scriptPath?: string | null
  workingDir?: string | null
  agentIds?: string[]
  executionMode?: JobExecutionMode
  scheduleKind: ScheduleKind
  scheduleExpr: string
  enabled?: boolean
  resident?: boolean
  retryPolicy?: JobRetryPolicy | null
  maxConcurrency?: number
  timeoutSecs?: number
  labels?: Labels
}

export type UpdateJobInput = Partial<CreateJobInput>
export interface WorkspaceCatalog {
  defaultId: string | null
  ids: string[]
  gitRepositories: Record<string, boolean | null>
  infos?: WorkspaceInfo[]
}

export interface WorkspaceInfo {
  /** Auto-increment primary key; `name` is the external identifier. */
  id: number
  name: string
  scriptRoot: string
  isDefault: boolean
  createdAt: string
}

export interface CreateWorkspaceRequest {
  name: string
  scriptRoot: string
}

/** Omitted fields keep their current value. */
export interface UpdateWorkspaceRequest {
  name?: string
  scriptRoot?: string
}

/** How the console is served, and what to fix when the session cookie cannot work. */
export interface ConsoleSecurity {
  env: 'production' | 'dev'
  /** Session cookie carries `Secure`. */
  cookieSecure: boolean
  /** This request arrived over HTTPS, or from a loopback host. */
  secureRequest: boolean
  /** Always-shown, actionable messages; empty when nothing is wrong. */
  warnings: string[]
}
