use chrono::{DateTime, Utc};
use serde::{Deserialize, Deserializer, Serialize};
use uuid::Uuid;

use crate::model::{Job, Labels, RunStatus, ScheduleKind};
use crate::release::GitVersion;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ScriptChangeKind {
    Added,
    Modified,
    Deleted,
}

#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ScriptChange {
    pub path: String,
    pub kind: ScriptChangeKind,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct ScriptChanges {
    pub paths: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub changes: Option<Vec<ScriptChange>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub revision: Option<String>,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ScriptCommitRequest {
    pub paths: Vec<String>,
    pub message: String,
    pub revision: Option<String>,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ScriptVersionSource {
    Git,
    Snapshot,
}

/// Uniform pagination envelope used by list endpoints.
#[derive(Debug, Clone, Serialize, Deserialize)]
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
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct JobView {
    #[serde(flatten)]
    pub job: Job,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub next_run_at: Option<DateTime<Utc>>,
}

// ── Job management ──────────────────────────────────────────────────────────

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CreateJobRequest {
    pub name: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub command: String,
    pub script_path: Option<String>,
    pub working_dir: Option<String>,
    /// Candidate agents; an empty list allows any matching node.
    pub agent_ids: Option<Vec<Uuid>>,
    /// Legacy single-node input, used only when `agentIds` is omitted.
    pub agent_id: Option<Uuid>,
    pub schedule_kind: ScheduleKind,
    #[serde(default)]
    pub schedule_expr: String,
    pub enabled: Option<bool>,
    pub max_concurrency: Option<i64>,
    pub timeout_secs: Option<i64>,
    #[serde(default)]
    pub labels: Labels,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UpdateJobRequest {
    pub name: Option<String>,
    pub description: Option<String>,
    pub command: Option<String>,
    #[serde(default, deserialize_with = "deserialize_some")]
    pub script_path: Option<Option<String>>,
    /// An empty string clears the working directory.
    pub working_dir: Option<String>,
    /// Omit to keep the current list, or pass `[]` to allow any matching node.
    pub agent_ids: Option<Vec<Uuid>>,
    /// Legacy single-node input, used only when `agentIds` is omitted.
    #[serde(default, deserialize_with = "deserialize_some")]
    pub agent_id: Option<Option<Uuid>>,
    pub schedule_kind: Option<ScheduleKind>,
    pub schedule_expr: Option<String>,
    pub enabled: Option<bool>,
    pub max_concurrency: Option<i64>,
    pub timeout_secs: Option<i64>,
    pub labels: Option<Labels>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TriggerJobResponse {
    pub run_id: Uuid,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct JobSchedulePreview {
    pub enabled: bool,
    pub run_times: Vec<DateTime<Utc>>,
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
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ScriptSummary {
    /// Path relative to the scripts directory, with `/` separators.
    pub name: String,
    pub size: i64,
    pub modified_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ScriptListResponse {
    /// Absolute path of the configured scripts directory.
    pub dir: String,
    pub items: Vec<ScriptSummary>,
    pub directories: Vec<String>,
    pub release_enabled: bool,
    pub version_source: Option<ScriptVersionSource>,
    pub released_version: Option<GitVersion>,
    pub released_scripts: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ScriptPath {
    pub name: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ScriptDetail {
    pub name: String,
    pub content: String,
    pub size: i64,
    pub modified_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UpdateScriptRequest {
    pub content: String,
}

// ── Dashboard ──────────────────────────────────────────────────────────────

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DashboardSummary {
    pub jobs_total: i64,
    pub jobs_enabled: i64,
    pub agents_total: i64,
    pub agents_online: i64,
    pub runs_today: i64,
    pub runs_succeeded_today: i64,
    pub runs_failed_today: i64,
    pub queued_runs: i64,
    pub running_runs: i64,
    pub success_rate: f64,
}

// ── Agent protocol ─────────────────────────────────────────────────────────

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentRegisterRequest {
    pub name: String,
    pub hostname: String,
    pub os: String,
    pub arch: String,
    pub version: String,
    #[serde(default)]
    pub labels: Labels,
    pub capacity: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentRegisterResponse {
    pub agent_id: Uuid,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HeartbeatRequest {
    pub agent_id: Uuid,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PollRequest {
    pub agent_id: Uuid,
    #[serde(default = "default_capacity")]
    pub capacity: i64,
    /// Missing on older agents, which must never receive release-backed tasks.
    pub ready_releases: Option<Vec<String>>,
}

fn default_capacity() -> i64 {
    1
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PollResponse {
    pub tasks: Vec<TaskAssignment>,
    pub pending_release: Option<String>,
}

/// Everything an agent needs in order to execute one queued run.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TaskAssignment {
    pub run_id: Uuid,
    pub job_id: Uuid,
    pub job_name: String,
    pub command: String,
    pub working_dir: Option<String>,
    pub timeout_secs: i64,
    pub labels: Labels,
    pub released_script: Option<crate::release::ReleasedScript>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TaskResultRequest {
    pub run_id: Uuid,
    pub agent_id: Uuid,
    pub status: RunStatus,
    pub exit_code: Option<i32>,
    pub output: Option<String>,
    pub error: Option<String>,
    pub duration_ms: Option<i64>,
}
