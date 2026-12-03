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
    RandomOne,
    All,
}

impl JobExecutionMode {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::RandomOne => "random_one",
            Self::All => "all",
        }
    }
}

impl std::str::FromStr for JobExecutionMode {
    type Err = String;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        match value {
            // Legacy value from before the modes were merged; behaves the
            // same as a randomly pinned single target now.
            "first_available" => Ok(Self::RandomOne),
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

/// How the delay between retries grows.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum RetryBackoff {
    #[default]
    Fixed,
    Exponential,
}

/// Server-side retry policy applied when a run fails or times out.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct JobRetryPolicy {
    /// Total attempts including the first one. `0` (or any non-positive
    /// value) means unlimited attempts; a value of 1 disables retries.
    pub max_attempts: i64,
    /// Base delay before the second attempt.
    pub delay_secs: i64,
    #[serde(default)]
    pub backoff: RetryBackoff,
}

impl JobRetryPolicy {
    /// Whether another attempt should follow the given attempt number.
    /// A non-positive `max_attempts` retries forever.
    pub const fn has_retry(self, attempt: i64) -> bool {
        self.max_attempts <= 0 || attempt < self.max_attempts
    }

    /// Delay before retrying after `attempt` (1-based).
    pub fn delay_after(self, attempt: i64) -> i64 {
        let multiplier = match self.backoff {
            RetryBackoff::Fixed => 1,
            RetryBackoff::Exponential => 1_i64 << attempt.saturating_sub(1).min(16),
        };
        self.delay_secs
            .saturating_mul(multiplier)
            .clamp(0, MAX_RETRY_DELAY_SECS)
    }
}

/// Accepts attempts 1–10 and delays 0–86400 seconds.
pub const MAX_RETRY_ATTEMPTS: i64 = 10;
pub const MAX_RETRY_DELAY_SECS: i64 = 86_400;

/// A named group used to organise standalone jobs in the console.
///
/// Groups are per workspace and do not affect scheduling or execution.
#[derive(Debug, Clone, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct JobGroup {
    pub id: Uuid,
    pub name: String,
    /// Ascending display order; groups with equal values sort by name.
    pub sort_order: i64,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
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
    /// Optional group membership. `None` means the job is ungrouped.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub group_id: Option<Uuid>,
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
    /// Automatic retries for failed or timed-out runs.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub retry_policy: Option<JobRetryPolicy>,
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
    /// Earliest time the server may lease this queued retry.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub retry_at: Option<DateTime<Utc>>,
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
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub retry_policy: Option<JobRetryPolicy>,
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
    /// Highest agent protocol this node has reported; 0 for builds that never sent one.
    #[serde(default)]
    pub protocol_version: u32,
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn retry_policy_counts_attempts_and_caps_delays() {
        let fixed = JobRetryPolicy {
            max_attempts: 3,
            delay_secs: 15,
            backoff: RetryBackoff::Fixed,
        };
        assert!(fixed.has_retry(1));
        assert!(fixed.has_retry(2));
        assert!(!fixed.has_retry(3));
        assert_eq!(fixed.delay_after(1), 15);
        assert_eq!(fixed.delay_after(2), 15);

        let exponential = JobRetryPolicy {
            max_attempts: 10,
            delay_secs: 10,
            backoff: RetryBackoff::Exponential,
        };
        assert_eq!(exponential.delay_after(1), 10);
        assert_eq!(exponential.delay_after(2), 20);
        assert_eq!(exponential.delay_after(3), 40);
        assert_eq!(exponential.delay_after(9), 2_560);
        assert_eq!(exponential.delay_after(30), MAX_RETRY_DELAY_SECS);
    }
}
