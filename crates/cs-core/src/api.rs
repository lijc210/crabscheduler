use chrono::{DateTime, Utc};
use serde::{Deserialize, Deserializer, Serialize};
use uuid::Uuid;

use crate::model::{
    Job, JobExecution, JobExecutionMode, JobRetryPolicy, Labels, RunStatus, ScheduleKind,
    WorkflowStep,
};
use crate::release::GitVersion;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum ScriptChangeKind {
    Added,
    Modified,
    Deleted,
}

#[derive(Debug, PartialEq, Eq, Serialize, Deserialize, utoipa::ToSchema)]
pub struct ScriptChange {
    pub path: String,
    pub kind: ScriptChangeKind,
}

#[derive(Debug, Serialize, Deserialize, utoipa::ToSchema)]
pub struct ScriptChanges {
    pub paths: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub changes: Option<Vec<ScriptChange>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub revision: Option<String>,
}

#[derive(Debug, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(deny_unknown_fields)]
pub struct ScriptCommitRequest {
    pub paths: Vec<String>,
    pub message: String,
    pub revision: Option<String>,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum ScriptVersionSource {
    Git,
    Snapshot,
}

/// Uniform pagination envelope used by list endpoints.
#[derive(Debug, Clone, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct Page<T> {
    pub items: Vec<T>,
    pub total: i64,
    pub limit: i64,
    pub offset: i64,
}

impl<T> Page<T> {
    pub fn new(items: Vec<T>, total: i64, limit: i64, offset: i64) -> Self {
        Self {
            items,
            total,
            limit,
            offset,
        }
    }
}

/// A job plus derived scheduling information for the UI.
#[derive(Debug, Clone, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct JobView {
    #[serde(flatten)]
    pub job: Job,
    /// Resolved group name, filled by the store via a join.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub group_name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub next_run_at: Option<DateTime<Utc>>,
}

// ── Job management ──────────────────────────────────────────────────────────

#[derive(Debug, Clone, Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct CreateJobRequest {
    pub name: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub command: String,
    pub execution: Option<crate::model::JobExecution>,
    pub notification: Option<crate::model::JobNotification>,
    /// Existing group to join; takes precedence over `groupName`.
    pub group_id: Option<Uuid>,
    /// Group name to join or create. An empty string leaves the job ungrouped.
    pub group_name: Option<String>,
    pub script_path: Option<String>,
    pub working_dir: Option<String>,
    /// Candidate agents; an empty list allows any matching node.
    pub agent_ids: Option<Vec<Uuid>>,
    pub execution_mode: Option<JobExecutionMode>,
    /// Legacy single-node input, used only when `agentIds` is omitted.
    pub agent_id: Option<Uuid>,
    pub schedule_kind: ScheduleKind,
    #[serde(default)]
    pub schedule_expr: String,
    pub enabled: Option<bool>,
    #[serde(default)]
    pub resident: bool,
    pub retry_policy: Option<JobRetryPolicy>,
    pub max_concurrency: Option<i64>,
    pub timeout_secs: Option<i64>,
    #[serde(default)]
    pub labels: Labels,
}

#[derive(Debug, Clone, Default, Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct UpdateJobRequest {
    pub name: Option<String>,
    pub description: Option<String>,
    pub command: Option<String>,
    #[serde(default, deserialize_with = "deserialize_some")]
    pub execution: Option<Option<crate::model::JobExecution>>,
    #[serde(default, deserialize_with = "deserialize_some")]
    pub notification: Option<Option<crate::model::JobNotification>>,
    /// Omit to keep the current group; pass `null` to leave the job ungrouped.
    #[serde(default, deserialize_with = "deserialize_some")]
    pub group_id: Option<Option<Uuid>>,
    /// Group name to join or create; an empty string leaves the job ungrouped.
    pub group_name: Option<String>,
    #[serde(default, deserialize_with = "deserialize_some")]
    pub script_path: Option<Option<String>>,
    /// An empty string clears the working directory.
    pub working_dir: Option<String>,
    /// Omit to keep the current list, or pass `[]` to allow any matching node.
    pub agent_ids: Option<Vec<Uuid>>,
    pub execution_mode: Option<JobExecutionMode>,
    /// Legacy single-node input, used only when `agentIds` is omitted.
    #[serde(default, deserialize_with = "deserialize_some")]
    pub agent_id: Option<Option<Uuid>>,
    pub schedule_kind: Option<ScheduleKind>,
    pub schedule_expr: Option<String>,
    pub enabled: Option<bool>,
    pub resident: Option<bool>,
    #[serde(default, deserialize_with = "deserialize_some")]
    pub retry_policy: Option<Option<JobRetryPolicy>>,
    pub max_concurrency: Option<i64>,
    pub timeout_secs: Option<i64>,
    pub labels: Option<Labels>,
}

/// A group plus the number of visible jobs it contains.
#[derive(Debug, Clone, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct JobGroupView {
    #[serde(flatten)]
    pub group: crate::model::JobGroup,
    pub job_count: i64,
}

#[derive(Debug, Clone, Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct CreateJobGroupRequest {
    pub name: String,
    pub sort_order: Option<i64>,
}

#[derive(Debug, Clone, Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct UpdateJobGroupRequest {
    pub name: Option<String>,
    pub sort_order: Option<i64>,
}

#[derive(Debug, Clone, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct TriggerJobResponse {
    pub run_id: Uuid,
    #[serde(default)]
    pub run_ids: Vec<Uuid>,
}

/// Clone an existing job. An empty body uses `"{name} 副本"` as the new name;
/// the cloned job always starts disabled.
#[derive(Debug, Clone, Default, Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct CloneJobRequest {
    pub name: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct JobSchedulePreview {
    pub enabled: bool,
    pub run_times: Vec<DateTime<Utc>>,
}

#[derive(Debug, Clone, Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct SaveWorkflowRequest {
    pub name: String,
    #[serde(default)]
    pub description: String,
    pub schedule_kind: ScheduleKind,
    #[serde(default)]
    pub schedule_expr: String,
    pub enabled: Option<bool>,
    #[serde(default)]
    pub notification: Option<crate::model::JobNotification>,
    /// Ordered workflow-owned steps; each starts once all of its dependencies
    /// succeeded.
    pub steps: Vec<SaveWorkflowStepRequest>,
}

#[derive(Debug, Clone, Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct SaveWorkflowStepRequest {
    pub id: Option<Uuid>,
    pub name: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub command: String,
    #[serde(default)]
    pub script_path: Option<String>,
    #[serde(default)]
    pub working_dir: Option<String>,
    #[serde(default = "default_workflow_step_execution_mode")]
    pub execution_mode: JobExecutionMode,
    #[serde(default = "default_workflow_step_concurrency")]
    pub max_concurrency: i64,
    #[serde(default = "default_workflow_step_timeout")]
    pub timeout_secs: i64,
    #[serde(default)]
    pub labels: Labels,
    /// Candidate nodes for this step; empty means any node matching `labels`.
    #[serde(default)]
    pub agent_ids: Vec<Uuid>,
    #[serde(default)]
    pub execution: Option<JobExecution>,
    #[serde(default)]
    pub retry_policy: Option<JobRetryPolicy>,
    /// Ids of the steps that must succeed first; empty means an entry step.
    #[serde(default)]
    pub depends_on: Vec<Uuid>,
}

impl SaveWorkflowStepRequest {
    pub fn into_step(self) -> WorkflowStep {
        WorkflowStep {
            id: self.id.unwrap_or_else(Uuid::new_v4),
            name: self.name,
            description: self.description,
            command: self.command,
            script_path: self.script_path,
            working_dir: self.working_dir,
            execution_mode: self.execution_mode,
            max_concurrency: self.max_concurrency,
            timeout_secs: self.timeout_secs,
            labels: self.labels,
            agent_ids: self.agent_ids,
            execution: self.execution,
            retry_policy: self.retry_policy,
            depends_on: self.depends_on,
        }
    }
}

fn default_workflow_step_execution_mode() -> JobExecutionMode {
    JobExecutionMode::RandomOne
}

fn default_workflow_step_timeout() -> i64 {
    300
}

fn default_workflow_step_concurrency() -> i64 {
    1
}

#[derive(Debug, Clone, Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct SetWorkflowEnabledRequest {
    pub enabled: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct WorkflowView {
    #[serde(flatten)]
    pub workflow: crate::model::Workflow,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub next_run_at: Option<DateTime<Utc>>,
}

#[derive(Debug, Clone, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct WorkflowRunPage {
    pub items: Vec<crate::model::WorkflowRun>,
    pub total: i64,
    pub limit: i64,
    pub offset: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct TriggerWorkflowResponse {
    pub workflow_run_id: Uuid,
}

/// Distinguish a missing field (`None`) from an explicit `null` (`Some(None)`).
fn deserialize_some<'de, T, D>(deserializer: D) -> Result<Option<T>, D::Error>
where
    T: Deserialize<'de>,
    D: Deserializer<'de>,
{
    T::deserialize(deserializer).map(Some)
}

// ── Script files ───────────────────────────────────────────────────────────

/// One regular file inside the configured scripts directory.
#[derive(Debug, Clone, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct ScriptSummary {
    /// Path relative to the scripts directory, with `/` separators.
    pub name: String,
    pub size: i64,
    pub modified_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct ScriptListResponse {
    /// Absolute path of the configured scripts directory.
    pub dir: String,
    pub items: Vec<ScriptSummary>,
    pub directories: Vec<String>,
    /// Compatibility field; the server always returns true.
    pub release_enabled: bool,
    pub version_source: Option<ScriptVersionSource>,
    pub released_version: Option<GitVersion>,
    /// Every file in the active release; a job may name any of them, since the
    /// runtime decides how it is loaded.
    #[serde(default)]
    pub released_files: Vec<String>,
    /// Files removed from `items` by the global script filters.
    #[serde(default)]
    pub hidden_count: i64,
}

pub const MAX_SCRIPT_HIDE_PATTERNS: usize = 100;
pub const MAX_SCRIPT_HIDE_PATTERN_CHARS: usize = 200;

/// Glob rules that hide script files from the console.
///
/// One rule set is stored in the primary database and applied to every
/// workspace, so the list looks the same everywhere.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct ScriptFilters {
    /// Wildcard patterns matched against paths relative to the scripts directory.
    #[serde(default)]
    pub hide_patterns: Vec<String>,
    /// Null until an administrator saves the rules.
    pub updated_at: Option<DateTime<Utc>>,
}

#[derive(Debug, Clone, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct ScriptPath {
    pub name: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct ScriptDetail {
    pub name: String,
    pub content: String,
    pub size: i64,
    pub modified_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct UpdateScriptRequest {
    pub content: String,
}

// ── Dashboard ──────────────────────────────────────────────────────────────

#[derive(Debug, Clone, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct DashboardSlowTask {
    pub job_name: String,
    pub average_duration_ms: f64,
    pub max_duration_ms: i64,
    pub runs: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct DashboardSummary {
    pub jobs_total: i64,
    pub jobs_enabled: i64,
    pub agents_total: i64,
    pub agents_online: i64,
    pub runs_count: i64,
    pub runs_succeeded: i64,
    pub runs_failed: i64,
    pub runs_timeout: i64,
    pub runs_queued: i64,
    pub runs_running: i64,
    pub runs_canceled: i64,
    pub success_rate: f64,
    pub slow_tasks: Vec<DashboardSlowTask>,
}

// ── Console accounts ────────────────────────────────────────────────────────

#[derive(Debug, Clone, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct ConsoleIdentity {
    pub username: String,
    pub is_admin: bool,
    pub can_write: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub dev_mode: bool,
}

#[derive(Debug, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct ConsoleUser {
    pub username: String,
    pub enabled: bool,
    pub can_write: bool,
    pub workspace_ids: Vec<String>,
    #[serde(default)]
    pub agent_ids: Vec<String>,
    #[serde(default)]
    pub agent_labels: Vec<AgentLabelGrant>,
}

#[derive(
    Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize, utoipa::ToSchema,
)]
#[serde(rename_all = "camelCase")]
pub struct AgentLabelGrant {
    pub key: String,
    pub value: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct AgentAccessOption {
    pub id: String,
    pub name: String,
    pub hostname: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct AgentAccessOptions {
    pub agents: Vec<AgentAccessOption>,
    pub labels: Vec<AgentLabelGrant>,
}

// ── Agent protocol ─────────────────────────────────────────────────────────

/// Agent-side protocol implemented by this build.
///
/// Bumped whenever the agent-facing contract changes in a way that older agent
/// builds cannot serve correctly. The server rejects lower versions instead of
/// letting them silently drop responses and strand leased runs.
pub const AGENT_PROTOCOL_VERSION: u32 = 2;

#[derive(Debug, Clone, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct AgentRegisterRequest {
    pub name: String,
    pub hostname: String,
    pub os: String,
    pub arch: String,
    pub version: String,
    #[serde(default)]
    pub labels: Labels,
    #[serde(default)]
    pub label: String,
    pub capacity: i64,
    /// Protocol implemented by the agent build; absent on older agents.
    #[serde(default)]
    pub protocol_version: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct AgentRegisterResponse {
    pub agent_id: Uuid,
}

/// Severity of a line in the agent's own runtime log.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "lowercase")]
pub enum AgentLogLevel {
    Error,
    Warn,
    Info,
    Debug,
    Trace,
}

impl AgentLogLevel {
    /// Numeric severity so consumers can filter by "this level or worse".
    pub fn severity(self) -> u8 {
        match self {
            AgentLogLevel::Trace => 0,
            AgentLogLevel::Debug => 1,
            AgentLogLevel::Info => 2,
            AgentLogLevel::Warn => 3,
            AgentLogLevel::Error => 4,
        }
    }
}

/// One line the node reported from its own runtime log.
#[derive(Debug, Clone, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct AgentLogEntry {
    /// Monotonic sequence within a single agent process; resets on restart.
    pub seq: u64,
    pub at: DateTime<Utc>,
    pub level: AgentLogLevel,
    /// Module or component that emitted the line.
    pub target: String,
    pub message: String,
}

/// A window of an agent's buffered log lines.
#[derive(Debug, Clone, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct AgentLogPage {
    pub entries: Vec<AgentLogEntry>,
    /// Highest sequence the server has stored for this node.
    pub latest_seq: u64,
    /// Lowest sequence still retained; anything older was overwritten.
    pub oldest_seq: u64,
    /// When the server last received log lines from this node.
    pub received_at: Option<DateTime<Utc>>,
}

#[derive(Debug, Clone, Default, Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct AgentLogQuery {
    /// Only return lines with a sequence greater than this value.
    #[serde(default)]
    pub after: u64,
    #[serde(default)]
    pub limit: Option<usize>,
}

/// Lines a single contact batch may carry; keeps the poll payload bounded.
pub const MAX_AGENT_LOG_ENTRIES: usize = 200;

/// Lines a console page may read at once. The server retains
/// [`AGENT_LOG_BUFFER_LINES`] per node, so one request can show all of them.
pub const MAX_AGENT_LOG_PAGE: usize = 500;

/// Characters kept per line before truncation, on both ends of the wire.
pub const MAX_AGENT_LOG_MESSAGE_CHARS: usize = 4096;

/// Lines retained per node by the server and by the agent's own buffer.
pub const AGENT_LOG_BUFFER_LINES: usize = 500;

/// How often the agent pushes lines while a console is watching the node.
pub const AGENT_LOG_STREAM_INTERVAL_MS: u64 = 1_000;

/// Lines the server keeps from its own runtime log.
pub const SERVER_LOG_BUFFER_LINES: usize = 2_000;

/// Lines a console may read from the server log in one request.
pub const MAX_SERVER_LOG_PAGE: usize = 1_000;

#[derive(Debug, Clone, Default, Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct ServerLogQuery {
    /// Only return lines with a sequence greater than this value.
    #[serde(default)]
    pub after: u64,
    #[serde(default)]
    pub limit: Option<usize>,
}

/// A window of the control plane's own runtime log.
#[derive(Debug, Clone, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct ServerLogPage {
    pub entries: Vec<AgentLogEntry>,
    pub latest_seq: u64,
    pub oldest_seq: u64,
    /// When this server process started, so the console can show its uptime.
    pub started_at: DateTime<Utc>,
    /// Listener address; several servers may be deployed, so name the instance.
    pub bind: String,
}

/// The control-plane process itself, described the way the console lists
/// execution nodes so both pages read the same way.
#[derive(Debug, Clone, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct ServerNodeOverview {
    /// Host name of the machine running this process.
    pub name: String,
    /// Listener address, which is how several instances are told apart.
    pub bind: String,
    pub version: String,
    pub started_at: DateTime<Utc>,
    /// Seconds since the process started.
    pub uptime_secs: i64,
    /// Workspaces this process serves.
    pub workspace_count: usize,
    pub online_agents: i64,
    pub total_agents: i64,
    pub running_runs: i64,
    pub queued_runs: i64,
}

/// Tells the agent to keep a dedicated log stream open for one node.
///
/// The server only sends this while a console is looking at the node's log
/// panel; the console reading the cache renews the subscription, so closing the
/// panel stops the stream without touching any persisted setting.
#[derive(Debug, Clone, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct AgentLogStream {
    /// Milliseconds between pushes; the agent keeps its own buffering.
    pub interval_ms: u64,
    /// Session of the lines the server already holds. A different value means
    /// the agent restarted and should resend its whole buffer.
    #[serde(default)]
    pub session: Option<Uuid>,
    /// Highest sequence already stored; the agent resumes after it.
    #[serde(default)]
    pub after_seq: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct AgentLogPushRequest {
    pub agent_id: Uuid,
    #[serde(default)]
    pub session: Option<Uuid>,
    #[serde(default)]
    pub entries: Vec<AgentLogEntry>,
}

#[derive(Debug, Clone, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct AgentLogPushResponse {
    /// Highest sequence stored after this push; the agent resumes after it.
    pub latest_seq: u64,
}

// ── Live run logs ──────────────────────────────────────────────────────────
//
// A run's stdout/stderr normally reach the server once, with the result. While
// somebody watches a running run, the agent also streams the lines it is
// reading; the server keeps them in memory only and drops them as soon as the
// run ends. Nothing here replaces the result payload.

/// Lines retained per run on both ends.
pub const RUN_LOG_BUFFER_LINES: usize = 2_000;

/// Lines a single push or console read may carry.
pub const MAX_RUN_LOG_ENTRIES: usize = 500;

/// Characters kept per line before truncation.
pub const MAX_RUN_LOG_LINE_CHARS: usize = 4_096;

/// How often the agent pushes lines while somebody watches the run.
pub const RUN_LOG_STREAM_INTERVAL_MS: u64 = 1_000;

/// Which pipe a line came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "lowercase")]
pub enum RunLogStreamName {
    Stdout,
    Stderr,
}

#[derive(Debug, Clone, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct RunLogEntry {
    pub seq: u64,
    pub at: DateTime<Utc>,
    pub stream: RunLogStreamName,
    pub text: String,
}

/// Tells the agent to stream one running run's output.
#[derive(Debug, Clone, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct RunLogStream {
    pub run_id: Uuid,
    /// Agent-process session that produced the buffered lines, once known.
    #[serde(default)]
    pub session: Option<Uuid>,
    /// Highest sequence the server already holds.
    #[serde(default)]
    pub after_seq: u64,
    pub interval_ms: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct AgentRunLogPushRequest {
    pub agent_id: Uuid,
    pub run_id: Uuid,
    pub session: Uuid,
    #[serde(default)]
    pub entries: Vec<RunLogEntry>,
    /// Lines dropped locally because the executor outran the stream.
    #[serde(default)]
    pub dropped: u64,
    /// The process ended; nothing more will follow.
    #[serde(default)]
    pub closed: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct AgentRunLogPushResponse {
    pub latest_seq: u64,
    /// Set when the server no longer wants this stream, e.g. the run finished.
    pub stop: bool,
}

#[derive(Debug, Clone, Default, Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct RunLogQuery {
    #[serde(default)]
    pub after: u64,
    #[serde(default)]
    pub limit: Option<usize>,
}

/// Upper bound for one bulk target, so a stale page cannot ask for thousands.
pub const MAX_BULK_RUN_DELETES: usize = 200;

#[derive(Debug, Clone, Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct DeleteRunsRequest {
    pub ids: Vec<Uuid>,
}

/// Outcome of a bulk delete: active runs and unknown ids are skipped instead of
/// failing the whole request.
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct DeleteRunsResult {
    pub deleted: u32,
    /// Still queued or running, so deleting them would orphan a live execution.
    pub skipped_active: u32,
    /// Already gone (deleted elsewhere or pruned by retention).
    pub missing: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct RunLogPage {
    pub entries: Vec<RunLogEntry>,
    pub latest_seq: u64,
    /// Lowest retained sequence; a larger `after` means lines were dropped.
    pub oldest_seq: u64,
    /// False once the run ended, when the buffer is discarded.
    pub running: bool,
    /// Lines the executor had to drop because nobody read them fast enough.
    #[serde(default)]
    pub dropped: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum AgentReleaseStatus {
    Ready,
    NotReady,
    Failed,
    /// The node does not report script release state at all (for example a
    /// plain-HTTP agent whose host is not trusted), so it cannot install a
    /// published version and must not be shown as waiting for one.
    Unsupported,
}

#[derive(Debug, Clone, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct AgentScriptRelease {
    pub version_id: String,
    pub status: AgentReleaseStatus,
    /// When the node last reported its release state; absent on legacy rows.
    #[serde(default)]
    pub reported_at: Option<DateTime<Utc>>,
    /// Why the last installation attempt failed; only set for `failed`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct AgentOverview {
    #[serde(flatten)]
    pub agent: crate::model::Agent,
    pub running_count: i64,
    #[serde(default)]
    pub capacity_override: Option<u32>,
    pub script_release: Option<AgentScriptRelease>,
    pub local_script_release: Option<AgentLocalScriptRelease>,
    /// The node reports an agent protocol older than this server supports.
    #[serde(default)]
    pub protocol_outdated: bool,
}

#[derive(Debug, Clone, Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct UpdateAgentRequest {
    pub accepts_tasks: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct AgentHeartbeatPolicy {
    pub poll_interval_secs: u64,
    pub check_interval_secs: u64,
    pub offline_after_secs: i64,
}

pub const MAX_LOG_CAPTURE_LINES: u32 = 10_000;
pub const MAX_LOG_STREAM_KIB: u32 = 10_240;

fn default_log_stream_kib() -> u32 {
    256
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct LogCapturePolicy {
    pub head_lines: u32,
    pub tail_lines: u32,
    #[serde(default = "default_log_stream_kib", rename = "maxStreamKiB")]
    pub max_stream_kib: u32,
}

impl Default for LogCapturePolicy {
    fn default() -> Self {
        Self {
            head_lines: 100,
            tail_lines: 1000,
            max_stream_kib: default_log_stream_kib(),
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct RetentionPolicy {
    pub run_retention_days: u32,
    pub script_release_retention_count: u32,
    pub agent_release_retention_count: u32,
}

pub const DEFAULT_RETENTION_POLICY: RetentionPolicy = RetentionPolicy {
    run_retention_days: 30,
    script_release_retention_count: 10,
    agent_release_retention_count: 5,
};

#[derive(Debug, Clone, Copy, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct RuntimeSettings {
    pub agent_heartbeat: AgentHeartbeatPolicy,
    #[serde(default)]
    pub log_capture: LogCapturePolicy,
    #[serde(default)]
    pub retention: RetentionPolicy,
    /// Disable a task or workflow after this many consecutive failed batches.
    /// `0` keeps the guard off.
    #[serde(default = "default_auto_disable_after_failures")]
    pub auto_disable_after_failures: u32,
    /// Null until the database defaults have been changed.
    pub updated_at: Option<DateTime<Utc>>,
}

/// Consecutive failed batches that trips the failure guard out of the box.
pub const DEFAULT_AUTO_DISABLE_AFTER_FAILURES: u32 = 10;

/// Upper bound for the failure guard; anything larger is a typo.
pub const MAX_AUTO_DISABLE_AFTER_FAILURES: u32 = 100;

pub(crate) const fn default_auto_disable_after_failures() -> u32 {
    DEFAULT_AUTO_DISABLE_AFTER_FAILURES
}

pub const DEFAULT_AGENT_POLL_INTERVAL_SECS: u64 = 5;
pub const MAX_AGENT_POLL_INTERVAL_SECS: u64 = i32::MAX as u64;
pub const AGENT_POLL_INTERVAL_HEADER: &str = "x-cs-agent-poll-interval-secs";

#[derive(Debug, Clone, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct AgentLocalScriptRelease {
    pub version_id: String,
    pub published_at: DateTime<Utc>,
    pub summary: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct AgentReleaseReport {
    /// Absent on agents that do not support releases.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ready_releases: Option<Vec<String>>,
    /// Version IDs for which the most recent installation attempt failed.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub failed_releases: Option<Vec<String>>,
    /// Why the most recent installation of each failed version failed, keyed by
    /// commit. A separate map rather than a field on `failed_releases` so an
    /// older server, which only knows the id list, keeps accepting reports from
    /// a newer agent; agents that cannot say why leave it out.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub release_errors: Option<std::collections::BTreeMap<String, String>>,
}

#[derive(Debug, Clone, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct HeartbeatRequest {
    pub agent_id: Uuid,
    #[serde(flatten)]
    pub releases: AgentReleaseReport,
}

#[derive(Debug, Clone, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct HeartbeatResponse {
    pub pending_release: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct PollRequest {
    pub agent_id: Uuid,
    #[serde(default = "default_capacity")]
    pub capacity: i64,
    #[serde(flatten)]
    pub releases: AgentReleaseReport,
}

fn default_capacity() -> i64 {
    1
}

#[derive(Debug, Clone, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct PollResponse {
    pub tasks: Vec<TaskAssignment>,
    /// Version required by an eligible queued run.
    pub pending_release: Option<String>,
    /// Current publication, independently of queued runs.
    pub current_release: Option<String>,
}

/// Everything an agent needs in order to execute one queued run.
#[derive(Debug, Clone, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct TaskAssignment {
    pub run_id: Uuid,
    pub job_id: Uuid,
    pub job_name: String,
    pub command: String,
    pub working_dir: Option<String>,
    pub timeout_secs: i64,
    #[serde(default)]
    pub resident: bool,
    pub labels: Labels,
    pub released_script: Option<crate::release::ReleasedScript>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub execution: Option<crate::model::JobExecution>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub runtime: Option<ExecutionRuntime>,
}

#[derive(Debug, Clone, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct ExecutionRuntime {
    pub id: String,
    pub name: String,
    pub program: String,
    #[serde(default)]
    pub args: Vec<String>,
    #[serde(default)]
    pub env: Labels,
}

#[derive(Debug, Serialize, utoipa::ToSchema)]
pub struct ExecutionRuntimeOption {
    pub id: String,
    pub name: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct TaskResultRequest {
    pub run_id: Uuid,
    pub agent_id: Uuid,
    pub status: RunStatus,
    pub exit_code: Option<i32>,
    pub output: Option<String>,
    /// Standard error, separate from standard output for new agents.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stderr: Option<String>,
    pub error: Option<String>,
    pub duration_ms: Option<i64>,
}
/// Workspace name: unique, shown in the console, and used as the identifier in
/// scoped API paths, grants and per-workspace storage. Relaxed enough for
/// human names (including non-ASCII), strict enough to stay a single safe path
/// component.
pub fn valid_workspace_name(name: &str) -> bool {
    let trimmed = name.trim();
    !trimmed.is_empty()
        && trimmed.chars().count() <= 64
        && !trimmed.starts_with('.')
        && !trimmed
            .chars()
            .any(|c| matches!(c, '/' | '\\' | '\0') || c.is_control())
}

#[derive(Debug, Clone, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct WorkspaceInfo {
    /// Auto-increment primary key; `name` is the external identifier.
    pub id: i64,
    /// Unique workspace name; also used in scoped API paths and grants.
    pub name: String,
    pub script_root: String,
    pub is_default: bool,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct CreateWorkspaceRequest {
    /// Unique workspace name; becomes the workspace's identifier.
    pub name: String,
    /// Existing script directory visible to the server process.
    pub script_root: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct UpdateWorkspaceRequest {
    /// New unique name. Omit to keep the current name.
    #[serde(default)]
    pub name: Option<String>,
    /// New script directory visible to the server process. Omit to keep the
    /// current directory.
    #[serde(default)]
    pub script_root: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct WorkspaceCatalog {
    /// Name of the default workspace, `null` before the first workspace exists.
    /// A fresh installation starts with no workspace at all: the console then
    /// guides the administrator through creating one.
    pub default_id: Option<String>,
    pub ids: Vec<String>,
    /// Whether each workspace root is a Git worktree; null if it could not be classified.
    #[serde(default)]
    pub git_repositories: std::collections::BTreeMap<String, Option<bool>>,
    /// Full workspace metadata for the administrator console.
    #[serde(default)]
    pub infos: Vec<WorkspaceInfo>,
}

pub const MAX_AGENT_WORKSPACES: usize = 32;
pub const MAX_AGENT_BATCH_RESULTS: usize = 8;
pub const MAX_AGENT_ACTIVE_RUNS: usize = 256;
pub const MAX_TASK_TIMEOUT_SECS: i64 = 86_400;
pub const MAX_AGENT_BATCH_BYTES: usize = 24 * 1024 * 1024;
// Reserve 1 MiB for workspace metadata, separators and the surrounding object.
pub const MAX_AGENT_BATCH_RESULT_BYTES: usize = MAX_AGENT_BATCH_BYTES - 1024 * 1024;

#[derive(Debug, Clone, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct AgentContactRequest {
    pub registration: AgentRegisterRequest,
    /// Protocol implemented by the agent build; absent on older agents.
    #[serde(default)]
    pub protocol_version: u32,
    /// The single global node identity shared by every workspace contact.
    /// Optional for older clients that registered implicitly while contacting.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_id: Option<Uuid>,
    pub capacity: usize,
    /// Keep the request open while waiting for work. Older agents default to false.
    #[serde(default)]
    pub long_poll: bool,
    #[serde(default)]
    pub supports_execution_options: bool,
    /// Runs executing or awaiting a result receipt, across all workspaces.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub occupied_slots: Option<usize>,
    /// Identifies one agent process; a new value tells the server to drop the
    /// previously buffered lines because sequence numbers restarted.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub log_session: Option<Uuid>,
    /// Runtime log lines the server has not stored yet, oldest first.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub logs: Vec<AgentLogEntry>,
    pub workspaces: Vec<WorkspaceContact>,
}

#[derive(Debug, Clone, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct WorkspaceContact {
    /// Omitted only when addressing the legacy/default workspace.
    pub workspace_id: Option<String>,
    /// Running executions and finished executions still awaiting a receipt.
    /// Omitted by agents that do not report individual runs.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub active_run_ids: Option<Vec<Uuid>>,
    #[serde(flatten)]
    pub releases: AgentReleaseReport,
    #[serde(default)]
    pub results: Vec<TaskResultRequest>,
}

#[derive(Debug, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct AgentContactResponse {
    /// The global node identity used for every workspace in this contact.
    pub agent_id: Uuid,
    pub poll_interval_secs: u64,
    #[serde(default)]
    pub log_capture: LogCapturePolicy,
    #[serde(default)]
    pub release_retention_count: u32,
    /// Effective node capacity for agents that report occupied slots.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effective_capacity: Option<usize>,
    /// Present only while a console is watching this node's log panel.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub log_stream: Option<AgentLogStream>,
    /// Runs whose live log panel is open; usually empty.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub run_log_streams: Vec<RunLogStream>,
    /// Replies appear in the same order as the submitted workspaces.
    pub workspaces: Vec<WorkspaceContactResponse>,
}

#[derive(Debug, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct WorkspaceContactResponse {
    pub workspace_id: String,
    #[serde(flatten)]
    pub poll: PollResponse,
    pub results: Vec<ResultReceipt>,
    #[serde(default)]
    pub cancelled_run_ids: Vec<Uuid>,
    pub error: Option<String>,
}

#[derive(Debug, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct ResultReceipt {
    pub run_id: Uuid,
    /// False means a transient problem; keep the result and retry it.
    pub final_receipt: bool,
    pub error: Option<String>,
}

#[cfg(test)]
mod tests {
    use super::AgentReleaseReport;

    /// An agent that predates failure reasons sends only the id list; a newer
    /// server must read it exactly as before.
    #[test]
    fn a_release_report_without_reasons_still_parses() {
        let report: AgentReleaseReport = serde_json::from_str(
            r#"{"readyReleases":["aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"],
                "failedReleases":["bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb"]}"#,
        )
        .unwrap();
        assert_eq!(
            report.ready_releases.as_deref().map(<[String]>::len),
            Some(1)
        );
        assert_eq!(
            report.failed_releases.as_deref().map(<[String]>::len),
            Some(1)
        );
        assert_eq!(report.release_errors, None);
    }

    /// The reasons ride in their own field, so a server that only knows the id
    /// list ignores them instead of rejecting the whole contact.
    #[test]
    fn reasons_travel_beside_the_id_list() {
        let report: AgentReleaseReport = serde_json::from_str(
            r#"{"failedReleases":["bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb"],
                "releaseErrors":{"bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb":"cached release is damaged"}}"#,
        )
        .unwrap();
        let errors = report.release_errors.expect("reasons");
        assert_eq!(
            errors.get(&"b".repeat(40)).map(String::as_str),
            Some("cached release is damaged")
        );

        // Nothing is emitted when a node cannot say why.
        let silent = serde_json::to_value(AgentReleaseReport::default()).unwrap();
        assert_eq!(silent, serde_json::json!({}));
    }
}
