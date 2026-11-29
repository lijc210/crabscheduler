use std::collections::BTreeMap;
use std::fmt;
use std::str::FromStr;

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

/// Free-form key/value metadata attached to jobs and agents.
pub type Labels = BTreeMap<String, String>;

/// How a job decides when it should run.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum ScheduleKind {
    /// Standard cron expression. 5 fields (minute granularity) or 6 fields
    /// (second granularity) are accepted.
    Cron,
    /// Fixed delay between runs, e.g. `30s`, `5m`, `2h`.
    Interval,
    /// Only ever triggered explicitly through the API/web UI.
    Manual,
}

impl ScheduleKind {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Cron => "cron",
            Self::Interval => "interval",
            Self::Manual => "manual",
        }
    }
}

impl fmt::Display for ScheduleKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for ScheduleKind {
    type Err = String;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        match value {
            "cron" => Ok(Self::Cron),
            "interval" => Ok(Self::Interval),
            "manual" => Ok(Self::Manual),
            other => Err(format!("unknown schedule kind `{other}`")),
        }
    }
}

/// Lifecycle of a single job execution.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum RunStatus {
    /// Waiting in the queue for an agent to pick it up.
    Queued,
    /// Leased to an agent, which is expected to report a result.
    Running,
    Succeeded,
    Failed,
    /// The agent did not report back before its lease expired, or the job
    /// exceeded its timeout.
    Timeout,
    Canceled,
}

impl RunStatus {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Queued => "queued",
            Self::Running => "running",
            Self::Succeeded => "succeeded",
            Self::Failed => "failed",
            Self::Timeout => "timeout",
            Self::Canceled => "canceled",
        }
    }

    pub const fn is_active(self) -> bool {
        matches!(self, Self::Queued | Self::Running)
    }

    pub const fn is_terminal(self) -> bool {
        !self.is_active()
    }
}

impl fmt::Display for RunStatus {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for RunStatus {
    type Err = String;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        match value {
            "queued" => Ok(Self::Queued),
            "running" => Ok(Self::Running),
            "succeeded" => Ok(Self::Succeeded),
            "failed" => Ok(Self::Failed),
            "timeout" => Ok(Self::Timeout),
            "canceled" => Ok(Self::Canceled),
            other => Err(format!("unknown run status `{other}`")),
        }
    }
}

/// What caused a run to be created.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum TriggerKind {
    Schedule,
    Manual,
}

/// Lifecycle of a workflow execution.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum WorkflowRunStatus {
    Queued,
    Running,
    Succeeded,
    Failed,
    Canceled,
}

impl WorkflowRunStatus {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Queued => "queued",
            Self::Running => "running",
            Self::Succeeded => "succeeded",
            Self::Failed => "failed",
            Self::Canceled => "canceled",
        }
    }
}

impl fmt::Display for WorkflowRunStatus {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for WorkflowRunStatus {
    type Err = String;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        match value {
            "queued" => Ok(Self::Queued),
            "running" => Ok(Self::Running),
            "succeeded" => Ok(Self::Succeeded),
            "failed" => Ok(Self::Failed),
            "canceled" => Ok(Self::Canceled),
            other => Err(format!("unknown workflow run status `{other}`")),
        }
    }
}

impl TriggerKind {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Schedule => "schedule",
            Self::Manual => "manual",
        }
    }
}

impl fmt::Display for TriggerKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for TriggerKind {
    type Err = String;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        match value {
            "schedule" => Ok(Self::Schedule),
            "manual" => Ok(Self::Manual),
            other => Err(format!("unknown trigger kind `{other}`")),
        }
    }
}

/// Presence of an executor node.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum AgentStatus {
    Online,
    Offline,
}

impl AgentStatus {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Online => "online",
            Self::Offline => "offline",
        }
    }
}

impl fmt::Display for AgentStatus {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for AgentStatus {
    type Err = String;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        match value {
            "online" => Ok(Self::Online),
            "offline" => Ok(Self::Offline),
            other => Err(format!("unknown agent status `{other}`")),
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum JobExecutionMode {
    #[default]
    FirstAvailable,
    RandomOne,
    All,
}

impl JobExecutionMode {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::FirstAvailable => "first_available",
            Self::RandomOne => "random_one",
            Self::All => "all",
        }
    }
}

impl std::str::FromStr for JobExecutionMode {
    type Err = String;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        match value {
            "first_available" => Ok(Self::FirstAvailable),
            "random_one" => Ok(Self::RandomOne),
            "all" => Ok(Self::All),
            other => Err(format!("unknown job execution mode `{other}`")),
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct JobExecution {
    pub runtime_id: Option<String>,
    #[serde(default)]
    pub args: Vec<String>,
    #[serde(default)]
    pub env: Labels,
}

/// A scheduled unit of work owned by the control plane.
#[derive(Debug, Clone, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct Job {
    pub id: Uuid,
    pub name: String,
    pub description: String,
    /// Shell command executed by the agent.
    pub command: String,
    #[serde(default)]
    pub execution: Option<JobExecution>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub notification: Option<JobNotification>,
    #[serde(default)]
    pub script_path: Option<String>,
    pub working_dir: Option<String>,
    /// Eligible agents. An empty list allows any agent that meets the label requirements.
    #[serde(default)]
    pub agent_ids: Vec<Uuid>,
    #[serde(default)]
    pub execution_mode: JobExecutionMode,
    pub schedule_kind: ScheduleKind,
    pub schedule_expr: String,
    pub enabled: bool,
    /// Keep one long-running execution alive and restart it after failures.
    #[serde(default)]
    pub resident: bool,
    #[serde(skip)]
    pub resident_stopped: bool,
    /// Maximum number of trigger batches with queued or running executions.
    pub max_concurrency: i64,
    pub timeout_secs: i64,
    /// Task requirements. An agent must provide every pair to receive the job.
    pub labels: Labels,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum NotificationEvent {
    Started,
    Succeeded,
    Failed,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct JobNotification {
    pub webhook_id: Uuid,
    pub events: Vec<NotificationEvent>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct WebhookDefaults {
    pub webhook_id: Option<Uuid>,
    pub events: Vec<NotificationEvent>,
}

impl Default for WebhookDefaults {
    fn default() -> Self {
        Self {
            webhook_id: None,
            events: vec![
                NotificationEvent::Started,
                NotificationEvent::Succeeded,
                NotificationEvent::Failed,
            ],
        }
    }
}

/// One execution of a [`Job`].
#[derive(Debug, Clone, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct JobRun {
    pub id: Uuid,
    pub job_id: Uuid,
    /// Denormalised for list views; filled by the store via a join.
    pub job_name: Option<String>,
    #[serde(default)]
    pub script_commit: Option<String>,
    pub agent_id: Option<Uuid>,
    #[serde(default)]
    pub target_agent_id: Option<Uuid>,
    pub status: RunStatus,
    pub trigger: TriggerKind,
    pub attempt: i64,
    pub exit_code: Option<i32>,
    /// Captured stdout/stderr, truncated by the agent.
    pub output: Option<String>,
    pub stderr: Option<String>,
    pub error: Option<String>,
    pub duration_ms: Option<i64>,
    pub queued_at: DateTime<Utc>,
    pub started_at: Option<DateTime<Utc>>,
    pub finished_at: Option<DateTime<Utc>>,
    pub lease_expires_at: Option<DateTime<Utc>>,
}

#[derive(Debug, Clone, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct Workflow {
    pub id: Uuid,
    pub name: String,
    pub description: String,
    pub schedule_kind: ScheduleKind,
    pub schedule_expr: String,
    pub enabled: bool,
    #[serde(default)]
    pub notification: Option<JobNotification>,
    #[serde(default)]
    pub steps: Vec<WorkflowStep>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

/// An execution step owned by a workflow, independent of standalone jobs.
#[derive(Debug, Clone, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct WorkflowStep {
    pub id: Uuid,
    pub name: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub command: String,
    #[serde(default)]
    pub script_path: Option<String>,
    #[serde(default)]
    pub working_dir: Option<String>,
    pub execution_mode: JobExecutionMode,
    pub max_concurrency: i64,
    pub timeout_secs: i64,
    #[serde(default)]
    pub labels: Labels,
    #[serde(default)]
    pub execution: Option<JobExecution>,
}

#[derive(Debug, Clone, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct WorkflowRun {
    pub id: Uuid,
    pub workflow_id: Uuid,
    pub workflow_name: Option<String>,
    pub status: WorkflowRunStatus,
    pub trigger: TriggerKind,
    pub queued_at: DateTime<Utc>,
    pub started_at: Option<DateTime<Utc>>,
    pub finished_at: Option<DateTime<Utc>>,
    #[serde(default)]
    pub steps: Vec<WorkflowRunStep>,
}

#[derive(Debug, Clone, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct WorkflowRunStep {
    pub job_id: Uuid,
    pub job_name: String,
    pub position: i64,
    pub status: String,
    pub job_run: Option<JobRun>,
}

/// A registered executor node.
#[derive(Debug, Clone, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct Agent {
    pub id: Uuid,
    pub name: String,
    pub hostname: String,
    pub os: String,
    pub arch: String,
    pub version: String,
    pub labels: Labels,
    #[serde(default)]
    pub label: String,
    pub capacity: i64,
    pub status: AgentStatus,
    pub accepts_tasks: bool,
    pub last_heartbeat_at: DateTime<Utc>,
    pub online_since: DateTime<Utc>,
    pub registered_at: DateTime<Utc>,
}
