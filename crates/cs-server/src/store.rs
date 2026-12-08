use std::collections::BTreeMap;
use std::path::Path;
use std::str::FromStr;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::Arc;
use std::time::Duration;

use chrono::{DateTime, SecondsFormat, Utc};
use cs_core::api::{
    AgentHeartbeatPolicy, AgentLocalScriptRelease, AgentOverview, AgentRegisterRequest,
    AgentReleaseStatus, AgentScriptRelease, CreateWorkspaceRequest, DashboardSlowTask,
    DashboardSummary, DeleteRunsResult, ExecutionRuntime, JobGroupView, LogCapturePolicy, Page,
    RetentionPolicy, RuntimeSettings, ScriptChange, ScriptChangeKind, ScriptFilters,
    TaskAssignment, TaskResultRequest, WorkspaceInfo, AGENT_PROTOCOL_VERSION,
    DEFAULT_AUTO_DISABLE_AFTER_FAILURES, DEFAULT_RETENTION_POLICY, MAX_TASK_TIMEOUT_SECS,
};
use cs_core::model::{
    Agent, AgentStatus, DisableReason, Job, JobExecutionMode, JobGroup, JobRetryPolicy, JobRun,
    Labels, RunStatus, ScheduleKind, TriggerKind, Workflow, WorkflowRun, WorkflowRunStatus,
    WorkflowRunStep, WorkflowStep,
};
use cs_core::release::{GitVersion, Publication, ReleaseManifest, ReleasedScript};
use cs_core::{CsError, CsResult};
use sqlx::sqlite::{SqliteConnectOptions, SqliteJournalMode, SqlitePoolOptions, SqliteRow};
use sqlx::{QueryBuilder, Row, Sqlite, SqlitePool};
use uuid::Uuid;

use crate::run_logs::{EncodedLog, RunLogs};
use crate::script_filters;

const JOB_COLUMNS: &str = "id, name, description, command, working_dir, agent_ids, schedule_kind, \
     schedule_expr, enabled, disable_reason, max_concurrency, timeout_secs, labels, created_at, updated_at, script_path, execution_mode, execution, notification, resident, resident_stopped, retry_policy, group_id";

const RESULT_GRACE_SECS: i64 = 60;

/// Shown when a run was failed server-side instead of by the agent, so the
/// console never renders an empty failure.
const LEASE_EXPIRED_ERROR: &str = "lease expired before the agent reported a result";

const RUN_COLUMNS: &str =
    "r.id, r.job_id, j.name AS job_name, r.agent_id, r.target_agent_id, r.status, r.trigger, \
     r.attempt, r.exit_code, r.duration_ms, r.queued_at, r.retry_at, r.started_at, \
     r.finished_at, r.lease_expires_at, r.script_commit";

const AGENT_COLUMNS: &str =
    "id, name, hostname, os, arch, version, protocol_version, labels, label, capacity, status, \
     accepts_tasks, last_heartbeat_at, online_since, registered_at";

/// Filters accepted by [`Store::list_runs`].
#[derive(Debug, Clone)]
pub struct RunFilter {
    pub job_id: Option<Uuid>,
    pub agent_id: Option<Uuid>,
    pub status: Option<RunStatus>,
    pub queued_after: Option<DateTime<Utc>>,
    /// Restrict to runs of resident (`true`) or scheduled (`false`) jobs.
    pub resident: Option<bool>,
    pub limit: i64,
    pub offset: i64,
}

pub struct LeaseOptions {
    pub accepts_tasks: bool,
    pub capacity: i64,
    pub reports_runs: bool,
    pub supports_execution_options: bool,
}

/// Aggregate counters behind the "server node" page.
pub struct ServerNodeCounts {
    pub total_agents: i64,
    pub online_agents: i64,
    pub running_runs: i64,
    pub queued_runs: i64,
}

/// SQLite-backed persistence layer.
///
/// What happened to one run while deleting it.
enum RunRemoval {
    Deleted,
    /// Still queued or running; removing it would orphan a live execution.
    Active,
    Missing,
}

/// All access goes through a connection pool and the schema is managed by
/// embedded migrations, so a fresh checkout only needs `cargo run`.
#[derive(Clone)]
pub struct Store {
    pub(crate) pool: SqlitePool,
    script_scope: Option<String>,
    /// Workspace this handle is scoped to. Every workspace-owned table carries
    /// a `workspace_id`, so a `None` handle can only reach global data
    /// (agents, console users, runtime settings) and is rejected elsewhere.
    workspace_id: Option<i64>,
    run_logs: RunLogs,
    /// Consecutive failed batches before a task or workflow is disabled.
    /// Shared with the runtime settings so a console edit applies to every
    /// workspace without restarting the server. `0` keeps the guard off.
    auto_disable_after_failures: Arc<AtomicU32>,
}

impl Store {
    pub async fn execution_runtimes(&self) -> CsResult<Vec<ExecutionRuntime>> {
        let raw: String =
            sqlx::query_scalar("SELECT execution_runtimes FROM runtime_settings WHERE id = 1")
                .fetch_one(&self.pool)
                .await
                .map_err(db_err)?;
        serde_json::from_str(&raw).map_err(CsError::internal)
    }

    pub async fn save_execution_runtimes(&self, runtimes: &[ExecutionRuntime]) -> CsResult<()> {
        sqlx::query("UPDATE runtime_settings SET execution_runtimes = ? WHERE id = 1")
            .bind(serde_json::to_string(runtimes).map_err(CsError::internal)?)
            .execute(&self.pool)
            .await
            .map_err(db_err)?;
        Ok(())
    }

    pub async fn runtime_settings(&self) -> CsResult<RuntimeSettings> {
        let row = sqlx::query("SELECT * FROM runtime_settings WHERE id = 1")
            .fetch_one(&self.pool)
            .await
            .map_err(db_err)?;
        let updated: Option<String> = row.try_get("updated_at").map_err(db_err)?;
        Ok(RuntimeSettings {
            agent_heartbeat: AgentHeartbeatPolicy {
                poll_interval_secs: row
                    .try_get::<i32, _>("poll_interval_secs")
                    .map_err(db_err)? as u64,
                check_interval_secs: row
                    .try_get::<i32, _>("check_interval_secs")
                    .map_err(db_err)? as u64,
                offline_after_secs: row.try_get("offline_after_secs").map_err(db_err)?,
            },
            log_capture: LogCapturePolicy {
                head_lines: row.try_get("log_head_lines").map_err(db_err)?,
                tail_lines: row.try_get("log_tail_lines").map_err(db_err)?,
                max_stream_kib: row.try_get("log_max_stream_kib").map_err(db_err)?,
            },
            retention: RetentionPolicy {
                run_retention_days: row.try_get("run_retention_days").map_err(db_err)?,
                script_release_retention_count: row
                    .try_get("script_release_retention_count")
                    .map_err(db_err)?,
                agent_release_retention_count: row
                    .try_get("agent_release_retention_count")
                    .map_err(db_err)?,
            },
            auto_disable_after_failures: row
                .try_get::<i64, _>("auto_disable_after_failures")
                .map_err(db_err)?
                .clamp(0, cs_core::api::MAX_AUTO_DISABLE_AFTER_FAILURES as i64)
                as u32,
            updated_at: updated.as_deref().map(parse_ts).transpose()?,
        })
    }

    pub(crate) async fn save_runtime_settings(
        &self,
        mut settings: RuntimeSettings,
    ) -> CsResult<RuntimeSettings> {
        let policy = settings.agent_heartbeat;
        let timestamp = to_ts(Utc::now());
        sqlx::query(
            "UPDATE runtime_settings SET poll_interval_secs = ?, check_interval_secs = ?, \
             offline_after_secs = ?, log_head_lines = ?, log_tail_lines = ?, log_max_stream_kib = ?, \
             run_retention_days = ?, script_release_retention_count = ?, agent_release_retention_count = ?, \
             auto_disable_after_failures = ?, updated_at = ? WHERE id = 1 RETURNING id",
        )
        .bind(policy.poll_interval_secs as i64)
        .bind(policy.check_interval_secs as i64)
        .bind(policy.offline_after_secs)
        .bind(settings.log_capture.head_lines)
        .bind(settings.log_capture.tail_lines)
        .bind(settings.log_capture.max_stream_kib)
        .bind(settings.retention.run_retention_days)
        .bind(settings.retention.script_release_retention_count)
        .bind(settings.retention.agent_release_retention_count)
        .bind(settings.auto_disable_after_failures as i64)
        .bind(&timestamp)
        .fetch_one(&self.pool)
        .await
        .map_err(db_err)?;
        settings.updated_at = Some(parse_ts(&timestamp)?);
        Ok(settings)
    }

    pub async fn script_filters(&self) -> CsResult<ScriptFilters> {
        let row = sqlx::query(
            "SELECT script_hidden_patterns, script_filters_updated_at FROM runtime_settings WHERE id = 1",
        )
        .fetch_one(&self.pool)
        .await
        .map_err(db_err)?;
        let stored: String = row.try_get("script_hidden_patterns").map_err(db_err)?;
        let updated_at: Option<String> =
            row.try_get("script_filters_updated_at").map_err(db_err)?;
        // An untouched row reports the shipped defaults, so a fresh install is
        // already clean. Once saved, the stored list is authoritative even if
        // the administrator removed every rule.
        let patterns = if updated_at.is_some() {
            serde_json::from_str(&stored)
                .map_err(|err| CsError::internal(format!("invalid stored script filters: {err}")))?
        } else {
            script_filters::default_hide_patterns()
        };
        Ok(ScriptFilters {
            hide_patterns: script_filters::validate(&patterns)?,
            updated_at: updated_at.as_deref().map(parse_ts).transpose()?,
        })
    }

    pub async fn save_script_filters(&self, patterns: &[String]) -> CsResult<ScriptFilters> {
        let timestamp = to_ts(Utc::now());
        let raw = serde_json::to_string(patterns).map_err(CsError::internal)?;
        sqlx::query(
            "UPDATE runtime_settings SET script_hidden_patterns = ?, \
             script_filters_updated_at = ? WHERE id = 1",
        )
        .bind(raw)
        .bind(&timestamp)
        .execute(&self.pool)
        .await
        .map_err(db_err)?;
        Ok(ScriptFilters {
            hide_patterns: patterns.to_vec(),
            updated_at: Some(parse_ts(&timestamp)?),
        })
    }

    pub async fn connect(database_url: &str) -> CsResult<Self> {
        ensure_parent_dir(database_url)?;

        let options = SqliteConnectOptions::from_str(database_url)
            .map_err(|err| CsError::internal(format!("invalid database url: {err}")))?;
        Self::connect_options(options).await
    }

    pub async fn connect_workspace(path: &Path) -> CsResult<Self> {
        Self::connect_options(SqliteConnectOptions::new().filename(path)).await
    }

    async fn connect_options(options: SqliteConnectOptions) -> CsResult<Self> {
        let run_logs = RunLogs::new(options.get_filename())?;
        let database = options.get_filename().to_path_buf();
        let options = options
            .create_if_missing(true)
            .journal_mode(SqliteJournalMode::Wal)
            .busy_timeout(Duration::from_secs(5))
            .foreign_keys(true);

        let pool = SqlitePoolOptions::new()
            .max_connections(8)
            .connect_with(options)
            .await
            .map_err(|err| {
                // SQLite reports an unwritable directory as a bare "unable to open
                // database file", so add the path and the ownership hint ourselves.
                let detail = err.to_string();
                if detail.contains("unable to open database file") || detail.contains("readonly") {
                    CsError::internal(crate::fs_hint::message_with_note(
                        &database,
                        "open the SQLite database",
                        detail,
                    ))
                } else {
                    db_err(err)
                }
            })?;

        // Detect a fresh database before migrations create the settings row. Existing
        // databases may deliberately disable cleanup with zero, even without a saved edit.
        let has_schema: bool = sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM sqlite_schema WHERE type = 'table' AND name = 'jobs')",
        )
        .fetch_one(&pool)
        .await
        .map_err(db_err)?;

        sqlx::migrate!("./migrations")
            .run(&pool)
            .await
            .map_err(|err| CsError::internal(format!("failed to run migrations: {err}")))?;

        ensure_agent_columns(&pool).await?;
        ensure_agent_identity_index(&pool).await?;

        if !has_schema {
            sqlx::query(
                "UPDATE runtime_settings SET run_retention_days = ?, script_release_retention_count = ?, \
                 agent_release_retention_count = ? WHERE id = 1 AND updated_at IS NULL",
            )
            .bind(DEFAULT_RETENTION_POLICY.run_retention_days)
            .bind(DEFAULT_RETENTION_POLICY.script_release_retention_count)
            .bind(DEFAULT_RETENTION_POLICY.agent_release_retention_count)
            .execute(&pool)
            .await
            .map_err(db_err)?;
        }

        let store = Self {
            pool,
            script_scope: None,
            workspace_id: None,
            run_logs,
            auto_disable_after_failures: Arc::new(AtomicU32::new(
                DEFAULT_AUTO_DISABLE_AFTER_FAILURES,
            )),
        };
        store.migrate_run_logs().await?;
        Ok(store)
    }

    async fn migrate_run_logs(&self) -> CsResult<()> {
        // Each batch is restart-safe: a log file is made durable before its SQLite text is
        // cleared. A failed transaction can leave an unreferenced file, never a lost log.
        loop {
            let mut tx = self
                .pool
                .begin_with("BEGIN IMMEDIATE")
                .await
                .map_err(db_err)?;
            let rows = sqlx::query(
                "SELECT id, job_id, output, error FROM job_runs \
                 WHERE output IS NOT NULL OR error IS NOT NULL ORDER BY id LIMIT 64",
            )
            .fetch_all(&mut *tx)
            .await
            .map_err(db_err)?;
            let done = rows.is_empty();
            for row in rows {
                let id: String = row.try_get("id").map_err(db_err)?;
                let job_id: String = row.try_get("job_id").map_err(db_err)?;
                let output: Option<&str> = row.try_get("output").map_err(db_err)?;
                let error: Option<&str> = row.try_get("error").map_err(db_err)?;
                let log = EncodedLog::new(output, error, None)?;
                let hash = log.as_ref().map(|log| log.hash.clone());
                if let Some(log) = log {
                    self.run_logs
                        .write(parse_uuid(&job_id)?, parse_uuid(&id)?, log)
                        .await?;
                }
                sqlx::query(
                    "UPDATE job_runs SET log_hash = ?, output = NULL, error = NULL WHERE id = ?",
                )
                .bind(hash)
                .bind(id)
                .execute(&mut *tx)
                .await
                .map_err(db_err)?;
            }
            tx.commit().await.map_err(db_err)?;
            if done {
                return Ok(());
            }
        }
    }

    /// Load workspaces from the database, seeding it once from the explicit
    /// bootstrap map when the table is empty and a bootstrap was provided.
    ///
    /// The database is the source of truth after that first run: changing the
    /// bootstrap value never silently rebinds a workspace to another directory.
    /// Without a bootstrap an empty table simply means "no workspace yet": the
    /// server starts and the console creates the first one.
    pub async fn load_workspaces(
        &self,
        bootstrap: &BTreeMap<String, String>,
    ) -> anyhow::Result<Vec<WorkspaceInfo>> {
        let mut tx = self.pool.begin_with("BEGIN IMMEDIATE").await?;
        let count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM workspaces")
            .fetch_one(&mut *tx)
            .await?;
        if count == 0 && !bootstrap.is_empty() {
            let default_name = if bootstrap.contains_key("default") {
                "default".to_owned()
            } else {
                bootstrap
                    .keys()
                    .next()
                    .expect("at least one workspace")
                    .clone()
            };
            let now = Utc::now().to_rfc3339_opts(SecondsFormat::Millis, true);
            for (name, root) in bootstrap {
                sqlx::query(
                    "INSERT INTO workspaces (name, script_root, is_default, created_at) \
                     VALUES (?, ?, ?, ?)",
                )
                .bind(name)
                .bind(root)
                .bind(i64::from(name == &default_name))
                .bind(&now)
                .execute(&mut *tx)
                .await?;
            }
        }
        tx.commit().await?;
        self.workspace_infos().await
    }

    pub async fn workspace_infos(&self) -> anyhow::Result<Vec<WorkspaceInfo>> {
        let rows = sqlx::query(
            "SELECT id, name, script_root, is_default, created_at FROM workspaces \
             ORDER BY is_default DESC, name",
        )
        .fetch_all(&self.pool)
        .await?;
        rows.into_iter()
            .map(|row| Self::workspace_info(&row).map_err(anyhow::Error::from))
            .collect()
    }

    pub async fn create_workspace(
        &self,
        request: &CreateWorkspaceRequest,
        is_default: bool,
    ) -> CsResult<WorkspaceInfo> {
        let mut tx = self
            .pool
            .begin_with("BEGIN IMMEDIATE")
            .await
            .map_err(db_err)?;
        for (column, value, message) in [
            ("name", &request.name, "空间名称已存在"),
            (
                "script_root",
                &request.script_root,
                "脚本目录已被其他空间使用",
            ),
        ] {
            let exists: bool = sqlx::query_scalar(&format!(
                "SELECT EXISTS (SELECT 1 FROM workspaces WHERE {column} = ?)"
            ))
            .bind(value)
            .fetch_one(&mut *tx)
            .await
            .map_err(db_err)?;
            if exists {
                return Err(CsError::conflict(message));
            }
        }
        let created_at = Utc::now().to_rfc3339_opts(SecondsFormat::Millis, true);
        sqlx::query(
            "INSERT INTO workspaces (name, script_root, is_default, created_at) \
             VALUES (?, ?, ?, ?)",
        )
        .bind(&request.name)
        .bind(&request.script_root)
        .bind(i64::from(is_default))
        .bind(&created_at)
        .execute(&mut *tx)
        .await
        .map_err(db_err)?;
        let row = sqlx::query(
            "SELECT id, name, script_root, is_default, created_at FROM workspaces WHERE name = ?",
        )
        .bind(&request.name)
        .fetch_one(&mut *tx)
        .await
        .map_err(db_err)?;
        tx.commit().await.map_err(db_err)?;
        Self::workspace_info(&row)
    }

    /// Rename a workspace and/or point it at another script directory.
    ///
    /// `name` is the external identifier used by scoped routes and console
    /// grants, so a rename also rewrites the stored grants of every console
    /// user. The default flag is never touched here: switching the default
    /// space would swap database roles, which is not a rename.
    pub async fn update_workspace(
        &self,
        current_name: &str,
        new_name: &str,
        script_root: &str,
    ) -> CsResult<WorkspaceInfo> {
        let mut tx = self
            .pool
            .begin_with("BEGIN IMMEDIATE")
            .await
            .map_err(db_err)?;
        let existing: Option<(i64, String)> =
            sqlx::query_as("SELECT id, script_root FROM workspaces WHERE name = ?")
                .bind(current_name)
                .fetch_optional(&mut *tx)
                .await
                .map_err(db_err)?;
        let (id, current_root) = existing.ok_or_else(|| CsError::not_found("工作空间不存在"))?;

        for (column, value, message) in [
            ("name", new_name, "空间名称已存在"),
            ("script_root", script_root, "脚本目录已被其他空间使用"),
        ] {
            let exists: bool = sqlx::query_scalar(&format!(
                "SELECT EXISTS (SELECT 1 FROM workspaces WHERE {column} = ? AND id <> ?)"
            ))
            .bind(value)
            .bind(id)
            .fetch_one(&mut *tx)
            .await
            .map_err(db_err)?;
            if exists {
                return Err(CsError::conflict(message));
            }
        }

        if new_name != current_name {
            sqlx::query("UPDATE workspaces SET name = ? WHERE id = ?")
                .bind(new_name)
                .bind(id)
                .execute(&mut *tx)
                .await
                .map_err(db_err)?;
            let users: Vec<(String, String)> =
                sqlx::query_as("SELECT username, workspace_ids FROM console_users")
                    .fetch_all(&mut *tx)
                    .await
                    .map_err(db_err)?;
            for (username, ids) in users {
                let Ok(mut grants) = serde_json::from_str::<Vec<String>>(&ids) else {
                    continue;
                };
                let Some(slot) = grants
                    .iter_mut()
                    .find(|grant| grant.as_str() == current_name)
                else {
                    continue;
                };
                *slot = new_name.to_owned();
                let encoded = serde_json::to_string(&grants)
                    .map_err(|err| CsError::internal(err.to_string()))?;
                sqlx::query("UPDATE console_users SET workspace_ids = ? WHERE username = ?")
                    .bind(encoded)
                    .bind(&username)
                    .execute(&mut *tx)
                    .await
                    .map_err(db_err)?;
            }
        }
        if script_root != current_root {
            sqlx::query("UPDATE workspaces SET script_root = ? WHERE id = ?")
                .bind(script_root)
                .bind(id)
                .execute(&mut *tx)
                .await
                .map_err(db_err)?;
        }

        let row = sqlx::query(
            "SELECT id, name, script_root, is_default, created_at FROM workspaces WHERE id = ?",
        )
        .bind(id)
        .fetch_one(&mut *tx)
        .await
        .map_err(db_err)?;
        tx.commit().await.map_err(db_err)?;
        Self::workspace_info(&row)
    }

    fn workspace_info(row: &SqliteRow) -> CsResult<WorkspaceInfo> {
        Ok(WorkspaceInfo {
            id: row.try_get::<i64, _>("id").map_err(db_err)?,
            name: row.try_get("name").map_err(db_err)?,
            script_root: row.try_get("script_root").map_err(db_err)?,
            is_default: row.try_get::<i64, _>("is_default").map_err(db_err)? != 0,
            created_at: parse_ts(row.try_get("created_at").map_err(db_err)?)?,
        })
    }

    pub fn with_script_scope(mut self, scope: String) -> Self {
        self.script_scope = Some(scope);
        self
    }

    /// Scope this handle to one workspace. The pool is shared, so this is a
    /// cheap clone that only changes which rows the workspace-owned tables see.
    pub fn with_workspace(mut self, workspace_id: i64) -> Self {
        self.workspace_id = Some(workspace_id);
        self
    }

    /// Workspace scope of this handle.
    ///
    /// Every query against a workspace-owned table binds this, so a handle
    /// without a scope is a programming error rather than "all workspaces".
    pub(crate) fn ws(&self) -> CsResult<i64> {
        self.workspace_id
            .ok_or_else(|| CsError::internal("store handle is not scoped to a workspace"))
    }

    // ── Jobs ────────────────────────────────────────────────────────────────

    pub async fn list_jobs(
        &self,
        enabled: Option<bool>,
        agent: Option<&Agent>,
    ) -> CsResult<Vec<Job>> {
        let eligibility = job_eligibility("?", "?");
        let sql = format!(
            "SELECT {JOB_COLUMNS} FROM jobs j
            WHERE workspace_id = ? AND workflow_owned = 0 AND deleted_at IS NULL
              AND (? IS NULL OR enabled = ?) AND (? IS NULL OR ({eligibility}))
            ORDER BY created_at DESC"
        );
        let agent_id = agent.map(|agent| agent.id.to_string());
        let rows = sqlx::query(&sql)
            .bind(self.ws()?)
            .bind(enabled)
            .bind(enabled)
            .bind(&agent_id)
            .bind(&agent_id)
            .bind(
                agent
                    .map(|agent| labels_to_json(&agent.labels))
                    .transpose()?,
            )
            .fetch_all(&self.pool)
            .await
            .map_err(db_err)?;
        rows.iter().map(row_to_job).collect()
    }

    /// Enabled jobs with a time-based schedule, used by the scheduler loop.
    pub async fn list_schedulable_jobs(&self) -> CsResult<Vec<Job>> {
        let sql = format!(
            "SELECT {JOB_COLUMNS} FROM jobs \
             WHERE workspace_id = ? AND workflow_owned = 0 AND deleted_at IS NULL AND enabled = 1
               AND (resident = 1 OR schedule_kind IN ('cron', 'interval'))
             ORDER BY created_at ASC"
        );
        let rows = sqlx::query(&sql)
            .bind(self.ws()?)
            .fetch_all(&self.pool)
            .await
            .map_err(db_err)?;
        rows.iter().map(row_to_job).collect()
    }

    pub async fn get_job(&self, id: Uuid) -> CsResult<Job> {
        let sql = format!(
            "SELECT {JOB_COLUMNS} FROM jobs WHERE workspace_id = ? AND id = ? AND deleted_at IS NULL"
        );
        let row = sqlx::query(&sql)
            .bind(self.ws()?)
            .bind(id.to_string())
            .fetch_optional(&self.pool)
            .await
            .map_err(db_err)?
            .ok_or_else(|| CsError::not_found(format!("job `{id}` not found")))?;
        row_to_job(&row)
    }

    /// Whether the row exists at all, including soft-deleted jobs.
    pub async fn job_exists(&self, id: Uuid) -> CsResult<bool> {
        sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM jobs WHERE workspace_id = ? AND id = ?)")
            .bind(self.ws()?)
            .bind(id.to_string())
            .fetch_one(&self.pool)
            .await
            .map_err(db_err)
    }

    /// 任务名称是否已被其他存活任务占用（忽略大小写）。
    ///
    /// 软删除的任务不占用名称；工作流运行产生的临时执行任务
    /// （`workflow_owned = 1`）同样不参与唯一约束。
    pub async fn job_name_taken(&self, name: &str, exclude_id: Option<Uuid>) -> CsResult<bool> {
        sqlx::query_scalar(
            "SELECT EXISTS(SELECT 1 FROM jobs WHERE workspace_id = ? AND name = ? COLLATE NOCASE \
             AND deleted_at IS NULL AND workflow_owned = 0 AND id != ?)",
        )
        .bind(self.ws()?)
        .bind(name)
        .bind(exclude_id.map(|id| id.to_string()).unwrap_or_default())
        .fetch_one(&self.pool)
        .await
        .map_err(db_err)
    }

    pub async fn insert_job(&self, job: &Job) -> CsResult<()> {
        let sql = "INSERT INTO jobs (workspace_id, id, name, description, command, working_dir, agent_ids, \
                    schedule_kind, schedule_expr, enabled, max_concurrency, timeout_secs, labels, \
                    created_at, updated_at, script_path, execution_mode, execution, notification, resident, resident_stopped, retry_policy, group_id) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)";
        sqlx::query(sql)
            .bind(self.ws()?)
            .bind(job.id.to_string())
            .bind(&job.name)
            .bind(&job.description)
            .bind(&job.command)
            .bind(&job.working_dir)
            .bind(serde_json::to_string(&job.agent_ids).map_err(CsError::internal)?)
            .bind(job.schedule_kind.as_str())
            .bind(&job.schedule_expr)
            .bind(i64::from(job.enabled))
            .bind(job.max_concurrency)
            .bind(job.timeout_secs)
            .bind(labels_to_json(&job.labels)?)
            .bind(to_ts(job.created_at))
            .bind(to_ts(job.updated_at))
            .bind(&job.script_path)
            .bind(job.execution_mode.as_str())
            .bind(encode_optional_json(job.execution.as_ref())?)
            .bind(encode_optional_json(job.notification.as_ref())?)
            .bind(i64::from(job.resident))
            .bind(i64::from(job.resident_stopped))
            .bind(encode_optional_json(job.retry_policy.as_ref())?)
            .bind(job.group_id.map(|id| id.to_string()))
            .execute(&self.pool)
            .await
            .map_err(db_err)?;
        Ok(())
    }

    pub async fn save_job(&self, job: &Job) -> CsResult<()> {
        let sql = "UPDATE jobs SET name = ?, description = ?, command = ?, working_dir = ?, \
                   agent_ids = ?, schedule_kind = ?, schedule_expr = ?, enabled = ?, \
                     disable_reason = CASE WHEN ? THEN NULL ELSE disable_reason END, \
                     max_concurrency = ?, timeout_secs = ?, labels = ?, updated_at = ?, script_path = ?, execution_mode = ?, execution = ?, notification = ?, resident = ?, resident_stopped = ?, retry_policy = ?, group_id = ? WHERE workspace_id = ? AND id = ?";
        let result = sqlx::query(sql)
            .bind(&job.name)
            .bind(&job.description)
            .bind(&job.command)
            .bind(&job.working_dir)
            .bind(serde_json::to_string(&job.agent_ids).map_err(CsError::internal)?)
            .bind(job.schedule_kind.as_str())
            .bind(&job.schedule_expr)
            .bind(i64::from(job.enabled))
            .bind(i64::from(job.enabled))
            .bind(job.max_concurrency)
            .bind(job.timeout_secs)
            .bind(labels_to_json(&job.labels)?)
            .bind(to_ts(job.updated_at))
            .bind(&job.script_path)
            .bind(job.execution_mode.as_str())
            .bind(encode_optional_json(job.execution.as_ref())?)
            .bind(encode_optional_json(job.notification.as_ref())?)
            .bind(i64::from(job.resident))
            .bind(i64::from(job.resident_stopped))
            .bind(encode_optional_json(job.retry_policy.as_ref())?)
            .bind(job.group_id.map(|id| id.to_string()))
            .bind(self.ws()?)
            .bind(job.id.to_string())
            .execute(&self.pool)
            .await
            .map_err(db_err)?;

        if result.rows_affected() == 0 {
            return Err(CsError::not_found(format!("job `{}` not found", job.id)));
        }
        Ok(())
    }

    // ── Job groups ──────────────────────────────────────────────────────────

    pub async fn list_job_groups(&self) -> CsResult<Vec<JobGroupView>> {
        let rows = sqlx::query(
            "SELECT g.id, g.name, g.sort_order, g.created_at, g.updated_at,
                    (SELECT COUNT(*) FROM jobs j
                      WHERE j.workspace_id = g.workspace_id AND j.group_id = g.id
                        AND j.deleted_at IS NULL AND j.workflow_owned = 0) AS job_count
             FROM job_groups g
             WHERE g.workspace_id = ?
             ORDER BY g.sort_order ASC, g.name ASC",
        )
        .bind(self.ws()?)
        .fetch_all(&self.pool)
        .await
        .map_err(db_err)?;
        rows.iter().map(row_to_job_group_view).collect()
    }

    pub async fn get_job_group(&self, id: Uuid) -> CsResult<JobGroup> {
        let row = sqlx::query(
            "SELECT id, name, sort_order, created_at, updated_at FROM job_groups \
             WHERE workspace_id = ? AND id = ?",
        )
        .bind(self.ws()?)
        .bind(id.to_string())
        .fetch_optional(&self.pool)
        .await
        .map_err(db_err)?
        .ok_or_else(|| CsError::not_found(format!("job group `{id}` not found")))?;
        row_to_job_group(&row)
    }

    /// Resolve the display name of a job's group in one query.
    pub async fn job_group_name(&self, id: Option<Uuid>) -> CsResult<Option<String>> {
        let Some(id) = id else {
            return Ok(None);
        };
        sqlx::query_scalar("SELECT name FROM job_groups WHERE workspace_id = ? AND id = ?")
            .bind(self.ws()?)
            .bind(id.to_string())
            .fetch_optional(&self.pool)
            .await
            .map_err(db_err)
    }

    /// All group names keyed by id, used to decorate job listings in one query.
    pub async fn job_group_names(&self) -> CsResult<BTreeMap<Uuid, String>> {
        let rows = sqlx::query("SELECT id, name FROM job_groups WHERE workspace_id = ?")
            .bind(self.ws()?)
            .fetch_all(&self.pool)
            .await
            .map_err(db_err)?;
        let mut names = BTreeMap::new();
        for row in &rows {
            names.insert(
                parse_uuid(&row.try_get::<String, _>("id").map_err(db_err)?)?,
                row.try_get("name").map_err(db_err)?,
            );
        }
        Ok(names)
    }

    pub async fn find_job_group_by_name(&self, name: &str) -> CsResult<Option<JobGroup>> {
        let row = sqlx::query(
            "SELECT id, name, sort_order, created_at, updated_at
             FROM job_groups WHERE workspace_id = ? AND name = ? COLLATE NOCASE",
        )
        .bind(self.ws()?)
        .bind(name)
        .fetch_optional(&self.pool)
        .await
        .map_err(db_err)?;
        row.as_ref().map(row_to_job_group).transpose()
    }

    pub async fn insert_job_group(&self, group: &JobGroup) -> CsResult<()> {
        sqlx::query(
            "INSERT INTO job_groups (workspace_id, id, name, sort_order, created_at, updated_at)
             VALUES (?, ?, ?, ?, ?, ?)",
        )
        .bind(self.ws()?)
        .bind(group.id.to_string())
        .bind(&group.name)
        .bind(group.sort_order)
        .bind(to_ts(group.created_at))
        .bind(to_ts(group.updated_at))
        .execute(&self.pool)
        .await
        .map_err(unique_conflict)?;
        Ok(())
    }

    pub async fn save_job_group(&self, group: &JobGroup) -> CsResult<()> {
        let result = sqlx::query(
            "UPDATE job_groups SET name = ?, sort_order = ?, updated_at = ? \
             WHERE workspace_id = ? AND id = ?",
        )
        .bind(&group.name)
        .bind(group.sort_order)
        .bind(to_ts(group.updated_at))
        .bind(self.ws()?)
        .bind(group.id.to_string())
        .execute(&self.pool)
        .await
        .map_err(unique_conflict)?;
        if result.rows_affected() == 0 {
            return Err(CsError::not_found(format!(
                "job group `{}` not found",
                group.id
            )));
        }
        Ok(())
    }

    /// Delete a group, optionally moving its jobs to "ungrouped" first.
    pub async fn delete_job_group(&self, id: Uuid, ungroup: bool) -> CsResult<()> {
        let count = self.count_job_group_jobs(id).await?;
        if count > 0 && !ungroup {
            return Err(CsError::conflict(format!(
                "分组下还有 {count} 个任务，请先移动任务或选择一并移出分组"
            )));
        }
        let mut tx = self
            .pool
            .begin_with("BEGIN IMMEDIATE")
            .await
            .map_err(db_err)?;
        if ungroup {
            sqlx::query("UPDATE jobs SET group_id = NULL WHERE workspace_id = ? AND group_id = ?")
                .bind(self.ws()?)
                .bind(id.to_string())
                .execute(&mut *tx)
                .await
                .map_err(db_err)?;
        }
        let result = sqlx::query("DELETE FROM job_groups WHERE workspace_id = ? AND id = ?")
            .bind(self.ws()?)
            .bind(id.to_string())
            .execute(&mut *tx)
            .await
            .map_err(db_err)?;
        if result.rows_affected() == 0 {
            return Err(CsError::not_found(format!("job group `{id}` not found")));
        }
        tx.commit().await.map_err(db_err)?;
        Ok(())
    }

    /// Find a group by name (ignoring ASCII case) or create it with the next
    /// sort position. Used when a job is saved with a group name.
    pub async fn find_or_create_job_group(&self, name: &str) -> CsResult<JobGroup> {
        if let Some(group) = self.find_job_group_by_name(name).await? {
            return Ok(group);
        }
        let now = Utc::now();
        let group = JobGroup {
            id: Uuid::new_v4(),
            name: name.to_owned(),
            sort_order: self.next_job_group_sort_order().await?,
            created_at: now,
            updated_at: now,
        };
        match self.insert_job_group(&group).await {
            Ok(()) => Ok(group),
            // Another request created the same name between the lookup and the
            // insert; reuse it instead of failing.
            Err(CsError::Conflict(_)) => self
                .find_job_group_by_name(name)
                .await?
                .ok_or_else(|| CsError::internal("job group disappeared during creation")),
            Err(error) => Err(error),
        }
    }

    pub async fn next_job_group_sort_order(&self) -> CsResult<i64> {
        let max: Option<i64> =
            sqlx::query_scalar("SELECT MAX(sort_order) FROM job_groups WHERE workspace_id = ?")
                .bind(self.ws()?)
                .fetch_one(&self.pool)
                .await
                .map_err(db_err)?;
        Ok(max.unwrap_or(0) + 1)
    }

    /// Visible (not deleted, not workflow-owned) jobs assigned to a group.
    pub async fn count_job_group_jobs(&self, id: Uuid) -> CsResult<i64> {
        sqlx::query_scalar(
            "SELECT COUNT(*) FROM jobs
              WHERE workspace_id = ? AND group_id = ? AND deleted_at IS NULL AND workflow_owned = 0",
        )
        .bind(self.ws()?)
        .bind(id.to_string())
        .fetch_one(&self.pool)
        .await
        .map_err(db_err)
    }

    pub async fn list_workflows(&self) -> CsResult<Vec<Workflow>> {
        let rows =
            sqlx::query("SELECT * FROM workflows WHERE workspace_id = ? ORDER BY created_at DESC")
                .bind(self.ws()?)
                .fetch_all(&self.pool)
                .await
                .map_err(db_err)?;
        let mut workflows = Vec::with_capacity(rows.len());
        for row in &rows {
            workflows.push(self.row_to_workflow(row).await?);
        }
        Ok(workflows)
    }

    pub async fn get_workflow(&self, id: Uuid) -> CsResult<Workflow> {
        let row = sqlx::query("SELECT * FROM workflows WHERE workspace_id = ? AND id = ?")
            .bind(self.ws()?)
            .bind(id.to_string())
            .fetch_optional(&self.pool)
            .await
            .map_err(db_err)?
            .ok_or_else(|| CsError::not_found(format!("workflow `{id}` not found")))?;
        self.row_to_workflow(&row).await
    }

    async fn row_to_workflow(&self, row: &SqliteRow) -> CsResult<Workflow> {
        let id = parse_uuid(&row.try_get::<String, _>("id").map_err(db_err)?)?;
        let rows = sqlx::query(
            "SELECT definition FROM workflow_steps WHERE workflow_id = ? ORDER BY position",
        )
        .bind(id.to_string())
        .fetch_all(&self.pool)
        .await
        .map_err(db_err)?;
        let steps = rows
            .iter()
            .map(|row| {
                let definition: String = row.try_get("definition").map_err(db_err)?;
                serde_json::from_str::<WorkflowStep>(&definition).map_err(CsError::internal)
            })
            .collect::<CsResult<Vec<_>>>()?;
        Ok(Workflow {
            id,
            name: row.try_get("name").map_err(db_err)?,
            description: row.try_get("description").map_err(db_err)?,
            schedule_kind: ScheduleKind::from_str(
                &row.try_get::<String, _>("schedule_kind").map_err(db_err)?,
            )
            .map_err(CsError::internal)?,
            schedule_expr: row.try_get("schedule_expr").map_err(db_err)?,
            enabled: row.try_get::<i64, _>("enabled").map_err(db_err)? != 0,
            disable_reason: row
                .try_get::<Option<String>, _>("disable_reason")
                .map_err(db_err)?
                .as_deref()
                .and_then(DisableReason::parse),
            notification: decode_optional_json(row, "notification")?,
            steps,
            created_at: parse_ts(&row.try_get::<String, _>("created_at").map_err(db_err)?)?,
            updated_at: parse_ts(&row.try_get::<String, _>("updated_at").map_err(db_err)?)?,
        })
    }

    pub async fn save_workflow(&self, workflow: &Workflow) -> CsResult<()> {
        let mut tx = self
            .pool
            .begin_with("BEGIN IMMEDIATE")
            .await
            .map_err(db_err)?;
        let exists: bool = sqlx::query_scalar(
            "SELECT EXISTS(SELECT 1 FROM workflows WHERE workspace_id = ? AND id = ?)",
        )
        .bind(self.ws()?)
        .bind(workflow.id.to_string())
        .fetch_one(&mut *tx)
        .await
        .map_err(db_err)?;
        if exists {
            let active: bool = sqlx::query_scalar(
                "SELECT EXISTS(SELECT 1 FROM workflow_runs WHERE workspace_id = ? AND workflow_id = ? AND status IN ('queued', 'running'))",
            )
            .bind(self.ws()?)
            .bind(workflow.id.to_string())
            .fetch_one(&mut *tx)
            .await
            .map_err(db_err)?;
            if active && workflow.enabled {
                return Err(CsError::conflict(
                    "工作流仍启用且有运行实例，请先暂停定时调度再修改",
                ));
            }
            sqlx::query(
                "UPDATE workflows SET name = ?, description = ?, schedule_kind = ?, schedule_expr = ?, enabled = ?, \
                 disable_reason = CASE WHEN ? THEN NULL ELSE disable_reason END, \
                 agent_ids = ?, notification = ?, updated_at = ? WHERE workspace_id = ? AND id = ?",
            )
            .bind(&workflow.name)
            .bind(&workflow.description)
            .bind(workflow.schedule_kind.as_str())
            .bind(&workflow.schedule_expr)
            .bind(i64::from(workflow.enabled))
            .bind(i64::from(workflow.enabled))
            .bind("[]")
            .bind(encode_optional_json(workflow.notification.as_ref())?)
            .bind(to_ts(workflow.updated_at))
            .bind(self.ws()?)
            .bind(workflow.id.to_string())
            .execute(&mut *tx)
            .await
            .map_err(db_err)?;
            sqlx::query("DELETE FROM workflow_steps WHERE workspace_id = ? AND workflow_id = ?")
                .bind(self.ws()?)
                .bind(workflow.id.to_string())
                .execute(&mut *tx)
                .await
                .map_err(db_err)?;
        } else {
            sqlx::query(
                "INSERT INTO workflows (workspace_id, id, name, description, schedule_kind, schedule_expr, enabled, created_at, updated_at, agent_ids, notification) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
            )
            .bind(self.ws()?)
            .bind(workflow.id.to_string())
            .bind(&workflow.name)
            .bind(&workflow.description)
            .bind(workflow.schedule_kind.as_str())
            .bind(&workflow.schedule_expr)
            .bind(i64::from(workflow.enabled))
            .bind(to_ts(workflow.created_at))
            .bind(to_ts(workflow.updated_at))
            .bind("[]")
            .bind(encode_optional_json(workflow.notification.as_ref())?)
            .execute(&mut *tx)
            .await
            .map_err(db_err)?;
        }

        for (position, step) in workflow.steps.iter().enumerate() {
            let definition = serde_json::to_string(step).map_err(CsError::internal)?;
            sqlx::query(
                "INSERT INTO workflow_steps (workspace_id, id, workflow_id, position, definition) VALUES (?, ?, ?, ?, ?)",
            )
            .bind(self.ws()?)
            .bind(step.id.to_string())
            .bind(workflow.id.to_string())
            .bind(position as i64)
            .bind(definition)
            .execute(&mut *tx)
            .await
            .map_err(db_err)?;
        }
        tx.commit().await.map_err(db_err)
    }

    pub async fn set_workflow_enabled(&self, id: Uuid, enabled: bool) -> CsResult<()> {
        let result = sqlx::query(
            "UPDATE workflows SET enabled = ?, \
             disable_reason = CASE WHEN ? THEN NULL ELSE disable_reason END, updated_at = ? \
             WHERE workspace_id = ? AND id = ?",
        )
        .bind(i64::from(enabled))
        .bind(i64::from(enabled))
        .bind(to_ts(Utc::now()))
        .bind(self.ws()?)
        .bind(id.to_string())
        .execute(&self.pool)
        .await
        .map_err(db_err)?;
        if result.rows_affected() == 0 {
            return Err(CsError::not_found(format!("workflow `{id}` not found")));
        }
        Ok(())
    }

    pub async fn is_workflow_job(&self, id: Uuid) -> CsResult<bool> {
        sqlx::query_scalar(
            "SELECT EXISTS(SELECT 1 FROM jobs WHERE workspace_id = ? AND id = ? AND workflow_owned = 1)",
        )
        .bind(self.ws()?)
        .bind(id.to_string())
            .fetch_one(&self.pool)
            .await
            .map_err(db_err)
    }

    pub async fn delete_workflow(&self, id: Uuid) -> CsResult<()> {
        let mut tx = self
            .pool
            .begin_with("BEGIN IMMEDIATE")
            .await
            .map_err(db_err)?;
        let active: bool = sqlx::query_scalar(
            "SELECT EXISTS(SELECT 1 FROM workflow_runs WHERE workspace_id = ? AND workflow_id = ? AND status IN ('queued', 'running'))",
        )
        .bind(self.ws()?)
        .bind(id.to_string())
        .fetch_one(&mut *tx)
        .await
        .map_err(db_err)?;
        if active {
            return Err(CsError::conflict("工作流运行期间不能删除"));
        }
        let result = sqlx::query("DELETE FROM workflows WHERE workspace_id = ? AND id = ?")
            .bind(self.ws()?)
            .bind(id.to_string())
            .execute(&mut *tx)
            .await
            .map_err(db_err)?;
        if result.rows_affected() == 0 {
            return Err(CsError::not_found(format!("workflow `{id}` not found")));
        }
        tx.commit().await.map_err(db_err)
    }

    /// Delete one finished workflow run together with its step runs and logs.
    pub async fn delete_workflow_run(&self, id: Uuid) -> CsResult<()> {
        let mut tx = self
            .pool
            .begin_with("BEGIN IMMEDIATE")
            .await
            .map_err(db_err)?;
        let status: Option<String> = sqlx::query_scalar(
            "SELECT status FROM workflow_runs WHERE workspace_id = ? AND id = ?",
        )
        .bind(self.ws()?)
        .bind(id.to_string())
        .fetch_optional(&mut *tx)
        .await
        .map_err(db_err)?;
        let status =
            status.ok_or_else(|| CsError::not_found(format!("workflow run `{id}` not found")))?;
        let status = WorkflowRunStatus::from_str(&status)
            .map_err(|_| CsError::internal(format!("invalid status for workflow run `{id}`")))?;
        if matches!(
            status,
            WorkflowRunStatus::Queued | WorkflowRunStatus::Running
        ) {
            return Err(CsError::conflict(
                "排队中或运行中的工作流记录不能删除，请等待执行结束",
            ));
        }
        let step_runs: Vec<(Option<String>,)> =
            sqlx::query_as("SELECT job_run_id FROM workflow_run_steps WHERE workflow_run_id = ?")
                .bind(id.to_string())
                .fetch_all(&mut *tx)
                .await
                .map_err(db_err)?;
        for run_id in step_runs.into_iter().filter_map(|(run_id,)| run_id) {
            match self
                .remove_finished_run(&mut tx, parse_uuid(&run_id)?)
                .await?
            {
                // An already pruned step run is not a reason to keep the record.
                RunRemoval::Deleted | RunRemoval::Missing => {}
                RunRemoval::Active => {
                    return Err(CsError::conflict(
                        "排队中或运行中的记录不能删除，请等待执行结束或先取消任务",
                    ))
                }
            }
        }
        let result = sqlx::query("DELETE FROM workflow_runs WHERE workspace_id = ? AND id = ?")
            .bind(self.ws()?)
            .bind(id.to_string())
            .execute(&mut *tx)
            .await
            .map_err(db_err)?;
        if result.rows_affected() == 0 {
            return Err(CsError::not_found(format!("workflow run `{id}` not found")));
        }
        tx.commit().await.map_err(db_err)?;
        self.clean_expired_logs().await
    }

    pub async fn list_schedulable_workflows(&self) -> CsResult<Vec<Workflow>> {
        let rows = sqlx::query(
            "SELECT * FROM workflows WHERE workspace_id = ? AND enabled = 1 AND schedule_kind IN ('cron', 'interval') ORDER BY created_at",
        )
        .bind(self.ws()?)
        .fetch_all(&self.pool)
        .await
        .map_err(db_err)?;
        let mut workflows = Vec::with_capacity(rows.len());
        for row in &rows {
            workflows.push(self.row_to_workflow(row).await?);
        }
        Ok(workflows)
    }

    pub async fn create_workflow_run(&self, id: Uuid, trigger: TriggerKind) -> CsResult<Uuid> {
        let workflow = self.get_workflow(id).await?;
        if workflow.steps.is_empty() {
            return Err(CsError::validation("工作流至少需要一个任务步骤"));
        }
        let mut tx = self
            .pool
            .begin_with("BEGIN IMMEDIATE")
            .await
            .map_err(db_err)?;
        let run_id = Uuid::new_v4();
        let now = to_ts(Utc::now());
        sqlx::query(
            "INSERT INTO workflow_runs (workspace_id, id, workflow_id, workflow_name, status, trigger, queued_at, notification) VALUES (?, ?, ?, ?, 'queued', ?, ?, ?)",
        )
        .bind(self.ws()?)
        .bind(run_id.to_string())
        .bind(workflow.id.to_string())
        .bind(&workflow.name)
        .bind(trigger.as_str())
        .bind(&now)
        .bind(encode_optional_json(workflow.notification.as_ref())?)
        .execute(&mut *tx)
        .await
        .map_err(db_err)?;
        // Run steps get their own ids so a run stays self-contained; dependency
        // edges are remapped from definition ids to those run-step ids.
        let run_step_ids = workflow
            .steps
            .iter()
            .map(|step| (step.id, Uuid::new_v4()))
            .collect::<std::collections::HashMap<_, _>>();
        for (position, step) in workflow.steps.iter().enumerate() {
            let execution_job_id = Uuid::new_v4();
            sqlx::query(
                "INSERT INTO jobs
                 (workspace_id, id, name, description, command, working_dir, agent_ids, schedule_kind, schedule_expr,
                  enabled, max_concurrency, timeout_secs, labels, created_at, updated_at, script_path,
                  execution_mode, execution, notification, resident, resident_stopped, workflow_owned,
                  retry_policy)
                 VALUES (?, ?, ?, ?, ?, ?, ?, 'manual', '', 1, ?, ?, ?, ?, ?, ?, ?, ?, ?, 0, 0, 1, ?)",
            )
            .bind(self.ws()?)
            .bind(execution_job_id.to_string())
            .bind(&step.name)
            .bind(&step.description)
            .bind(&step.command)
            .bind(&step.working_dir)
            // Candidate nodes are snapshotted with the step so a later edit of
            // the workflow never redirects an already queued run.
            .bind(serde_json::to_string(
                &step
                    .agent_ids
                    .iter()
                    .map(|id| id.to_string())
                    .collect::<Vec<_>>(),
            )
            .map_err(CsError::internal)?)
            .bind(step.max_concurrency)
            .bind(step.timeout_secs)
            .bind(labels_to_json(&step.labels)?)
            .bind(&now)
            .bind(&now)
            .bind(&step.script_path)
            .bind(step.execution_mode.as_str())
            .bind(encode_optional_json(step.execution.as_ref())?)
            .bind(Option::<String>::None)
            .bind(encode_optional_json(step.retry_policy.as_ref())?)
            .execute(&mut *tx)
            .await
            .map_err(db_err)?;
            let depends_on = step
                .depends_on
                .iter()
                .filter_map(|id| run_step_ids.get(id))
                .map(|id| id.to_string())
                .collect::<Vec<_>>();
            sqlx::query(
                "INSERT INTO workflow_run_steps (workspace_id, id, workflow_run_id, job_id, job_name, position, status, depends_on) VALUES (?, ?, ?, ?, ?, ?, 'waiting', ?)",
            )
            .bind(self.ws()?)
            .bind(run_step_ids[&step.id].to_string())
            .bind(run_id.to_string())
            .bind(execution_job_id.to_string())
            .bind(&step.name)
            .bind(position as i64)
            .bind(serde_json::to_string(&depends_on).map_err(CsError::internal)?)
            .execute(&mut *tx)
            .await
            .map_err(db_err)?;
        }
        tx.commit().await.map_err(db_err)?;
        Ok(run_id)
    }

    /// Whether any entry step of the graph (a step without dependencies) can be
    /// picked up right now. Entry steps are what a scheduled run starts with.
    pub async fn workflow_has_online_entry_agent(
        &self,
        workflow: &Workflow,
        agents: &[Agent],
    ) -> CsResult<bool> {
        Ok(workflow
            .steps
            .iter()
            .filter(|step| step.depends_on.is_empty())
            .any(|step| {
                agents.iter().any(|agent| {
                    agent.status == AgentStatus::Online
                        && agent.accepts_tasks
                        && (step.agent_ids.is_empty() || step.agent_ids.contains(&agent.id))
                        && labels_match(&step.labels, &agent.labels)
                })
            }))
    }

    pub async fn advance_workflow_runs(&self, agents: &[Agent]) -> CsResult<bool> {
        sqlx::query(
            "UPDATE workflow_run_steps SET
                 status = (SELECT CASE WHEN status = 'succeeded' THEN 'succeeded' ELSE 'failed' END FROM job_runs WHERE id = job_run_id),
                 finished_at = COALESCE((SELECT finished_at FROM job_runs WHERE id = job_run_id), ?)
             WHERE workspace_id = ? AND status IN ('queued', 'running') AND job_run_id IN (
                 SELECT id FROM job_runs WHERE workspace_id = ? AND status IN ('succeeded', 'failed', 'timeout', 'canceled')
             )",
        )
        .bind(to_ts(Utc::now()))
        .bind(self.ws()?)
        .bind(self.ws()?)
        .execute(&self.pool)
        .await
        .map_err(db_err)?;

        // Settle every active run first: skip propagation may strand whole
        // branches, and only settled runs are allowed to queue more steps.
        let active: Vec<String> = sqlx::query_scalar(
            "SELECT id FROM workflow_runs WHERE workspace_id = ? AND status IN ('queued', 'running')",
        )
        .bind(self.ws()?)
        .fetch_all(&self.pool)
        .await
        .map_err(db_err)?;
        if !active.is_empty() {
            let finished_at = to_ts(Utc::now());
            let mut tx = self
                .pool
                .begin_with("BEGIN IMMEDIATE")
                .await
                .map_err(db_err)?;
            for run_id in &active {
                Self::settle_workflow_run(
                    &mut tx,
                    parse_uuid(run_id)?,
                    &finished_at,
                    self.auto_disable_limit(),
                )
                .await?;
            }
            tx.commit().await.map_err(db_err)?;
        }

        let ready: Vec<String> = sqlx::query_scalar(
            "SELECT current.id FROM workflow_run_steps current
             JOIN workflow_runs r ON r.id = current.workflow_run_id
             WHERE current.workspace_id = ? AND r.workspace_id = ?
               AND current.status = 'waiting' AND r.status IN ('queued', 'running')
               AND NOT EXISTS (
                 SELECT 1 FROM json_each(current.depends_on) dependency
                 LEFT JOIN workflow_run_steps upstream ON upstream.id = dependency.value
                 WHERE upstream.id IS NULL OR upstream.status != 'succeeded'
               )
             ORDER BY r.queued_at, current.position LIMIT 100",
        )
        .bind(self.ws()?)
        .bind(self.ws()?)
        .fetch_all(&self.pool)
        .await
        .map_err(db_err)?;
        let mut queued_any = false;
        for step_id in ready {
            let parsed = parse_uuid(&step_id)?;
            match self
                .create_runs_inner(
                    self.workflow_step_job_id(parsed).await?,
                    TriggerKind::Schedule,
                    Some(parsed),
                    agents,
                )
                .await
            {
                Ok(runs) if !runs.is_empty() => queued_any = true,
                Ok(_) => {}
                Err(err) => {
                    tracing::warn!(step = %parsed, error = %err, "workflow step could not be queued yet");
                }
            }
        }
        Ok(queued_any)
    }

    /// Propagate skips along dependency edges and settle the run-level status.
    ///
    /// A waiting step can never run once one of its dependencies failed or was
    /// skipped, so it becomes `skipped` too. The propagation repeats until it
    /// reaches a fixed point, which collapses whole downstream chains (and
    /// diamonds) in a single pass while independent branches keep running. The
    /// run is finalized only when no step can make progress any more.
    async fn settle_workflow_run(
        tx: &mut sqlx::Transaction<'_, Sqlite>,
        workflow_run_id: Uuid,
        finished_at: &str,
        auto_disable_after: u32,
    ) -> CsResult<()> {
        let rows = sqlx::query(
            "SELECT id, status, depends_on FROM workflow_run_steps WHERE workflow_run_id = ?",
        )
        .bind(workflow_run_id.to_string())
        .fetch_all(&mut **tx)
        .await
        .map_err(db_err)?;
        let mut statuses: std::collections::HashMap<String, String> =
            std::collections::HashMap::with_capacity(rows.len());
        let mut dependencies: std::collections::HashMap<String, Vec<String>> =
            std::collections::HashMap::with_capacity(rows.len());
        for row in &rows {
            let id: String = row.try_get("id").map_err(db_err)?;
            let status: String = row.try_get("status").map_err(db_err)?;
            let raw: String = row.try_get("depends_on").map_err(db_err)?;
            statuses.insert(id.clone(), status);
            dependencies.insert(id, serde_json::from_str(&raw).unwrap_or_default());
        }

        let mut skipped = Vec::new();
        loop {
            let blocked = statuses
                .iter()
                .filter(|(id, status)| {
                    status.as_str() == "waiting"
                        && dependencies.get(*id).is_some_and(|deps| {
                            deps.iter().any(|dep| {
                                matches!(
                                    statuses.get(dep).map(String::as_str),
                                    Some("failed") | Some("skipped")
                                )
                            })
                        })
                })
                .map(|(id, _)| id.clone())
                .collect::<Vec<_>>();
            if blocked.is_empty() {
                break;
            }
            for id in blocked {
                statuses.insert(id.clone(), "skipped".to_owned());
                skipped.push(id);
            }
        }
        for id in &skipped {
            sqlx::query(
                "UPDATE workflow_run_steps SET status = 'skipped', finished_at = ? WHERE id = ? AND status = 'waiting'",
            )
            .bind(finished_at)
            .bind(id)
            .execute(&mut **tx)
            .await
            .map_err(db_err)?;
        }

        let mut failed = false;
        let mut pending = false;
        for status in statuses.values() {
            match status.as_str() {
                "succeeded" => {}
                "failed" | "skipped" => failed = true,
                _ => pending = true,
            }
        }
        if pending {
            return Ok(());
        }
        let status = if failed { "failed" } else { "succeeded" };
        let settled = sqlx::query(
            "UPDATE workflow_runs SET status = ?, finished_at = ? WHERE id = ? AND status IN ('queued', 'running')",
        )
        .bind(status)
        .bind(finished_at)
        .bind(workflow_run_id.to_string())
        .execute(&mut **tx)
        .await
        .map_err(db_err)?;
        if settled.rows_affected() == 0 || status != "failed" {
            return Ok(());
        }
        let workflow_id: String =
            sqlx::query_scalar("SELECT workflow_id FROM workflow_runs WHERE id = ?")
                .bind(workflow_run_id.to_string())
                .fetch_one(&mut **tx)
                .await
                .map_err(db_err)?;
        Self::auto_disable_failing_workflow(tx, &workflow_id, auto_disable_after).await
    }

    async fn workflow_step_job_id(&self, step_id: Uuid) -> CsResult<Uuid> {
        let job_id: String = sqlx::query_scalar(
            "SELECT job_id FROM workflow_run_steps WHERE workspace_id = ? AND id = ?",
        )
        .bind(self.ws()?)
        .bind(step_id.to_string())
        .fetch_one(&self.pool)
        .await
        .map_err(db_err)?;
        parse_uuid(&job_id)
    }

    pub async fn list_workflow_runs(
        &self,
        workflow_id: Option<Uuid>,
        status: Option<WorkflowRunStatus>,
        limit: i64,
        offset: i64,
    ) -> CsResult<(Vec<WorkflowRun>, i64)> {
        let status = status.map(|status| status.as_str());
        let total: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM workflow_runs WHERE workspace_id = ?
             AND (? IS NULL OR workflow_id = ?) AND (? IS NULL OR status = ?)",
        )
        .bind(self.ws()?)
        .bind(workflow_id.map(|id| id.to_string()))
        .bind(workflow_id.map(|id| id.to_string()))
        .bind(status)
        .bind(status)
        .fetch_one(&self.pool)
        .await
        .map_err(db_err)?;
        let rows = sqlx::query(
            "SELECT * FROM workflow_runs WHERE workspace_id = ?
             AND (? IS NULL OR workflow_id = ?) AND (? IS NULL OR status = ?)
             ORDER BY queued_at DESC LIMIT ? OFFSET ?",
        )
        .bind(self.ws()?)
        .bind(workflow_id.map(|id| id.to_string()))
        .bind(workflow_id.map(|id| id.to_string()))
        .bind(status)
        .bind(status)
        .bind(limit)
        .bind(offset)
        .fetch_all(&self.pool)
        .await
        .map_err(db_err)?;
        let mut runs = Vec::with_capacity(rows.len());
        for row in rows {
            runs.push(self.row_to_workflow_run(&row, false).await?);
        }
        Ok((runs, total))
    }

    pub async fn get_workflow_run(&self, id: Uuid) -> CsResult<WorkflowRun> {
        let row = sqlx::query("SELECT * FROM workflow_runs WHERE workspace_id = ? AND id = ?")
            .bind(self.ws()?)
            .bind(id.to_string())
            .fetch_optional(&self.pool)
            .await
            .map_err(db_err)?
            .ok_or_else(|| CsError::not_found(format!("workflow run `{id}` not found")))?;
        self.row_to_workflow_run(&row, true).await
    }

    async fn row_to_workflow_run(
        &self,
        row: &SqliteRow,
        include_steps: bool,
    ) -> CsResult<WorkflowRun> {
        let id = parse_uuid(&row.try_get::<String, _>("id").map_err(db_err)?)?;
        let mut steps = Vec::new();
        let rows = sqlx::query(
            "SELECT * FROM workflow_run_steps WHERE workflow_run_id = ? ORDER BY position",
        )
        .bind(id.to_string())
        .fetch_all(&self.pool)
        .await
        .map_err(db_err)?;
        for step in rows {
            let job_run_id: Option<String> = step.try_get("job_run_id").map_err(db_err)?;
            let job_run = if include_steps {
                match job_run_id {
                    Some(run_id) => {
                        let exists: bool = sqlx::query_scalar(
                            "SELECT EXISTS(SELECT 1 FROM job_runs WHERE id = ?)",
                        )
                        .bind(&run_id)
                        .fetch_one(&self.pool)
                        .await
                        .map_err(db_err)?;
                        if exists {
                            Some(self.get_run(parse_uuid(&run_id)?).await?)
                        } else {
                            None
                        }
                    }
                    None => None,
                }
            } else {
                None
            };
            let raw_depends_on: String = step.try_get("depends_on").map_err(db_err)?;
            steps.push(WorkflowRunStep {
                id: parse_uuid(&step.try_get::<String, _>("id").map_err(db_err)?)?,
                job_id: parse_uuid(&step.try_get::<String, _>("job_id").map_err(db_err)?)?,
                job_name: step.try_get("job_name").map_err(db_err)?,
                position: step.try_get("position").map_err(db_err)?,
                status: step.try_get("status").map_err(db_err)?,
                job_run,
                depends_on: serde_json::from_str::<Vec<String>>(&raw_depends_on)
                    .map_err(CsError::internal)?
                    .iter()
                    .map(|id| parse_uuid(id))
                    .collect::<CsResult<Vec<_>>>()?,
            });
        }
        Ok(WorkflowRun {
            id,
            workflow_id: parse_uuid(&row.try_get::<String, _>("workflow_id").map_err(db_err)?)?,
            workflow_name: Some(row.try_get("workflow_name").map_err(db_err)?),
            status: WorkflowRunStatus::from_str(
                &row.try_get::<String, _>("status").map_err(db_err)?,
            )
            .map_err(CsError::internal)?,
            trigger: TriggerKind::from_str(&row.try_get::<String, _>("trigger").map_err(db_err)?)
                .map_err(CsError::internal)?,
            queued_at: parse_ts(&row.try_get::<String, _>("queued_at").map_err(db_err)?)?,
            started_at: parse_optional_ts(row.try_get("started_at").map_err(db_err)?)?,
            finished_at: parse_optional_ts(row.try_get("finished_at").map_err(db_err)?)?,
            steps,
        })
    }

    /// Soft-delete a job.
    ///
    /// The row is kept so `job_runs` (and their log files) stay readable: the
    /// run listings join `jobs` to resolve the job name, so removing the parent
    /// would break history. Every job query filters on `deleted_at IS NULL`,
    /// which is what makes the job disappear from lists and stop scheduling.
    pub async fn delete_job(&self, id: Uuid) -> CsResult<()> {
        if self.is_workflow_job(id).await? {
            return Err(CsError::conflict("工作流执行快照不能作为普通任务删除"));
        }
        // Keep the deletion idempotent: deleting twice must not move the
        // timestamp, otherwise the historical boundary keeps drifting.
        let result = sqlx::query(
            "UPDATE jobs SET deleted_at = COALESCE(deleted_at, ?), enabled = 0 \
             WHERE workspace_id = ? AND id = ? AND deleted_at IS NULL",
        )
        .bind(to_ts(Utc::now()))
        .bind(self.ws()?)
        .bind(id.to_string())
        .execute(&self.pool)
        .await
        .map_err(db_err)?;
        if result.rows_affected() == 0 && !self.job_exists(id).await? {
            return Err(CsError::not_found(format!("job `{id}` not found")));
        }
        Ok(())
    }

    /// Permanently remove a job together with its runs and log files.
    pub async fn purge_job(&self, id: Uuid) -> CsResult<()> {
        if self.is_workflow_job(id).await? {
            return Err(CsError::conflict("工作流执行快照不能作为普通任务删除"));
        }
        let result = sqlx::query("DELETE FROM jobs WHERE workspace_id = ? AND id = ?")
            .bind(self.ws()?)
            .bind(id.to_string())
            .execute(&self.pool)
            .await
            .map_err(db_err)?;
        if result.rows_affected() == 0 {
            return Err(CsError::not_found(format!("job `{id}` not found")));
        }
        if let Err(err) = self.run_logs.remove_job(id).await {
            tracing::warn!(job_id = %id, error = %err, "could not remove deleted job's logs");
        }
        Ok(())
    }

    /// Number of runs a job would take with it if it were purged.
    pub async fn count_job_runs(&self, id: Uuid) -> CsResult<i64> {
        sqlx::query_scalar("SELECT COUNT(*) FROM job_runs WHERE workspace_id = ? AND job_id = ?")
            .bind(self.ws()?)
            .bind(id.to_string())
            .fetch_one(&self.pool)
            .await
            .map_err(db_err)
    }

    /// Counters for the "server node" page: total and online agents plus the
    /// runs currently occupying the queue.
    ///
    /// The console also renders this page before any workspace exists (a fresh
    /// installation, or right after the first workspace was created without a
    /// restart), where the handle has no workspace scope. Agents are global and
    /// the panel describes the whole instance, so an unscoped handle counts the
    /// runs of every workspace instead of failing with [`Store::ws`].
    pub async fn server_node_counts(&self) -> CsResult<ServerNodeCounts> {
        let scoped = self.workspace_id.is_some();
        let predicate = if scoped { "workspace_id = ? AND " } else { "" };
        let sql = format!(
            "SELECT (SELECT COUNT(*) FROM agents) AS total_agents,
                    (SELECT COUNT(*) FROM agents WHERE status = 'online') AS online_agents,
                    (SELECT COUNT(*) FROM job_runs WHERE {predicate}status = 'running') AS running_runs,
                    (SELECT COUNT(*) FROM job_runs WHERE {predicate}status = 'queued') AS queued_runs",
        );
        let mut query = sqlx::query(&sql);
        if let Some(workspace_id) = self.workspace_id {
            query = query.bind(workspace_id).bind(workspace_id);
        }
        let row = query.fetch_one(&self.pool).await.map_err(db_err)?;
        Ok(ServerNodeCounts {
            total_agents: row.try_get("total_agents").map_err(db_err)?,
            online_agents: row.try_get("online_agents").map_err(db_err)?,
            running_runs: row.try_get("running_runs").map_err(db_err)?,
            queued_runs: row.try_get("queued_runs").map_err(db_err)?,
        })
    }

    // ── Runs ────────────────────────────────────────────────────────────────

    pub async fn prune_runs(&self, cutoff: DateTime<Utc>) -> CsResult<()> {
        loop {
            let mut tx = self
                .pool
                .begin_with("BEGIN IMMEDIATE")
                .await
                .map_err(db_err)?;
            let rows: Vec<(String, String, Option<String>)> = sqlx::query_as(
                "DELETE FROM job_runs WHERE id IN (
                    SELECT id FROM job_runs WHERE workspace_id = ? AND finished_at < ?
                    AND status IN ('succeeded', 'failed', 'timeout', 'canceled')
                    ORDER BY finished_at LIMIT 500
                 ) RETURNING id, job_id, log_hash",
            )
            .bind(self.ws()?)
            .bind(to_ts(cutoff))
            .fetch_all(&mut *tx)
            .await
            .map_err(db_err)?;
            if rows.is_empty() {
                break;
            }
            // Commit the removal and filesystem work list together, so a restart can retry.
            for (run, job, hash) in rows {
                if let Some(hash) = hash {
                    sqlx::query("INSERT INTO expired_run_logs VALUES (?, ?, ?)")
                        .bind(run)
                        .bind(job)
                        .bind(hash)
                        .execute(&mut *tx)
                        .await
                        .map_err(db_err)?;
                }
            }
            tx.commit().await.map_err(db_err)?;
        }
        Ok(())
    }

    /// Delete one finished run and its archived log file.
    ///
    /// Active runs are refused: an agent may still be executing them, and a
    /// later result report would refer to a missing row. The log file is
    /// queued for removal in the same transaction as the row, then cleaned up
    /// through the same path as retention pruning so a restart can retry.
    pub async fn delete_run(&self, id: Uuid) -> CsResult<()> {
        let mut tx = self
            .pool
            .begin_with("BEGIN IMMEDIATE")
            .await
            .map_err(db_err)?;
        match self.remove_finished_run(&mut tx, id).await? {
            RunRemoval::Deleted => {}
            RunRemoval::Active => {
                return Err(CsError::conflict(
                    "排队中或运行中的记录不能删除，请等待执行结束或先取消任务",
                ))
            }
            RunRemoval::Missing => return Err(CsError::not_found(format!("run `{id}` not found"))),
        }
        tx.commit().await.map_err(db_err)?;
        self.clean_expired_logs().await
    }

    /// Delete several runs at once, one transaction for the whole batch.
    ///
    /// Unlike the single delete, active runs and ids that no longer exist are
    /// reported instead of aborting: a page can outlive a run, and failing the
    /// request would leave the operator with nothing deleted.
    pub async fn delete_runs(&self, ids: &[Uuid]) -> CsResult<DeleteRunsResult> {
        let mut tx = self
            .pool
            .begin_with("BEGIN IMMEDIATE")
            .await
            .map_err(db_err)?;
        let mut result = DeleteRunsResult::default();
        for id in ids {
            match self.remove_finished_run(&mut tx, *id).await? {
                RunRemoval::Deleted => result.deleted += 1,
                RunRemoval::Active => result.skipped_active += 1,
                RunRemoval::Missing => result.missing += 1,
            }
        }
        tx.commit().await.map_err(db_err)?;
        if result.deleted > 0 {
            self.clean_expired_logs().await?;
        }
        Ok(result)
    }

    /// Remove one run inside an existing transaction and queue its log file for
    /// cleanup. The caller commits the transaction before files are removed, so
    /// a restart can retry the filesystem work.
    async fn remove_finished_run(
        &self,
        tx: &mut sqlx::Transaction<'_, Sqlite>,
        id: Uuid,
    ) -> CsResult<RunRemoval> {
        let row: Option<(String, String, Option<String>)> = sqlx::query_as(
            "SELECT job_id, status, log_hash FROM job_runs WHERE workspace_id = ? AND id = ?",
        )
        .bind(self.ws()?)
        .bind(id.to_string())
        .fetch_optional(&mut **tx)
        .await
        .map_err(db_err)?;
        let Some((job_id, status, hash)) = row else {
            return Ok(RunRemoval::Missing);
        };
        let status = RunStatus::from_str(&status)
            .map_err(|_| CsError::internal(format!("invalid status for run `{id}`")))?;
        if status.is_active() {
            return Ok(RunRemoval::Active);
        }
        sqlx::query(
            "UPDATE workflow_run_steps SET job_run_id = NULL WHERE workspace_id = ? AND job_run_id = ?",
        )
        .bind(self.ws()?)
        .bind(id.to_string())
        .execute(&mut **tx)
        .await
        .map_err(db_err)?;
        sqlx::query("DELETE FROM job_runs WHERE workspace_id = ? AND id = ?")
            .bind(self.ws()?)
            .bind(id.to_string())
            .execute(&mut **tx)
            .await
            .map_err(db_err)?;
        if let Some(hash) = hash {
            sqlx::query("INSERT INTO expired_run_logs VALUES (?, ?, ?)")
                .bind(id.to_string())
                .bind(job_id)
                .bind(hash)
                .execute(&mut **tx)
                .await
                .map_err(db_err)?;
        }
        Ok(RunRemoval::Deleted)
    }

    pub async fn clean_expired_logs(&self) -> CsResult<()> {
        let mut after = String::new();
        loop {
            let logs: Vec<(String, String, String)> = sqlx::query_as(
                "SELECT run_id, job_id, log_hash FROM expired_run_logs
                 WHERE run_id > ? ORDER BY run_id LIMIT 500",
            )
            .bind(&after)
            .fetch_all(&self.pool)
            .await
            .map_err(db_err)?;
            if logs.is_empty() {
                return Ok(());
            }
            for (run, job, hash) in logs {
                match self
                    .run_logs
                    .remove(parse_uuid(&job)?, parse_uuid(&run)?, &hash)
                    .await
                {
                    Ok(()) => {
                        sqlx::query("DELETE FROM expired_run_logs WHERE run_id = ?")
                            .bind(&run)
                            .execute(&self.pool)
                            .await
                            .map_err(db_err)?;
                    }
                    Err(err) => {
                        tracing::warn!(run_id = %run, error = %err, "could not remove expired run log")
                    }
                }
                after = run;
            }
        }
    }

    /// Queue all runs for one trigger atomically. The write transaction serializes
    /// the SQL concurrency check and target selection with other database writes.
    pub async fn create_runs(
        &self,
        job_id: Uuid,
        trigger: TriggerKind,
        agents: &[Agent],
    ) -> CsResult<Vec<Uuid>> {
        self.create_runs_inner(job_id, trigger, None, agents).await
    }

    async fn create_runs_inner(
        &self,
        job_id: Uuid,
        trigger: TriggerKind,
        workflow_step_run_id: Option<Uuid>,
        agents: &[Agent],
    ) -> CsResult<Vec<Uuid>> {
        let mut tx = self
            .pool
            .begin_with("BEGIN IMMEDIATE")
            .await
            .map_err(db_err)?;
        let job_id = job_id.to_string();
        if let Some(step_id) = workflow_step_run_id {
            let ready: bool = sqlx::query_scalar(
                "SELECT EXISTS(SELECT 1 FROM workflow_run_steps current
                 JOIN workflow_runs r ON r.id = current.workflow_run_id
                 WHERE current.workspace_id = ? AND r.workspace_id = ?
                   AND current.id = ? AND current.status = 'waiting' AND r.status IN ('queued', 'running')
                   AND NOT EXISTS (
                       SELECT 1 FROM json_each(current.depends_on) dependency
                       LEFT JOIN workflow_run_steps upstream ON upstream.id = dependency.value
                       WHERE upstream.id IS NULL OR upstream.status != 'succeeded'))",
            )
            .bind(self.ws()?)
            .bind(self.ws()?)
            .bind(step_id.to_string())
            .fetch_one(&mut *tx)
            .await
            .map_err(db_err)?;
            if !ready {
                return Ok(Vec::new());
            }
        }
        let (mode, path, commit, enabled, raw_agent_ids, raw_labels, has_capacity): (
            String,
            Option<String>,
            Option<String>,
            bool,
            String,
            String,
            bool,
        ) =
            sqlx::query_as(
                "WITH active AS (SELECT s.commit_id, s.manifest FROM script_publications p
                   JOIN script_releases s ON s.commit_id = p.commit_id WHERE p.scope = ?
                   ORDER BY p.id DESC LIMIT 1)
                 SELECT j.execution_mode, j.script_path,
                    CASE WHEN EXISTS (SELECT 1 FROM json_each(active.manifest, '$.files')
                        WHERE value ->> '$.path' = j.script_path
                        AND (value ->> '$.executable' = 1 OR j.execution ->> '$.runtimeId' IS NOT NULL))
                        THEN active.commit_id END,
                     j.enabled = 1, j.agent_ids, j.labels,
                    (SELECT COUNT(DISTINCT COALESCE(r.trigger_id, r.id)) FROM job_runs r
                     WHERE r.workspace_id = j.workspace_id AND r.job_id = j.id
                       AND r.status IN ('queued', 'running')) < j.max_concurrency
                 FROM jobs j LEFT JOIN active ON 1 = 1
                 WHERE j.workspace_id = ? AND j.id = ? AND j.deleted_at IS NULL",
            )
            .bind(&self.script_scope)
            .bind(self.ws()?)
            .bind(&job_id)
            .fetch_optional(&mut *tx)
            .await
            .map_err(db_err)?
             .ok_or_else(|| CsError::not_found(format!("job `{job_id}` not found")))?;

        if let Some(step_id) = workflow_step_run_id.filter(|_| !enabled) {
            let finished_at = to_ts(Utc::now());
            let workflow_run_id: String = sqlx::query_scalar(
                "SELECT workflow_run_id FROM workflow_run_steps WHERE workspace_id = ? AND id = ?",
            )
            .bind(self.ws()?)
            .bind(step_id.to_string())
            .fetch_one(&mut *tx)
            .await
            .map_err(db_err)?;
            sqlx::query(
                "UPDATE workflow_run_steps SET status = 'failed', finished_at = ? WHERE workspace_id = ? AND id = ?",
            )
            .bind(&finished_at)
            .bind(self.ws()?)
            .bind(step_id.to_string())
            .execute(&mut *tx)
            .await
            .map_err(db_err)?;
            Self::settle_workflow_run(
                &mut tx,
                parse_uuid(&workflow_run_id)?,
                &finished_at,
                self.auto_disable_limit(),
            )
            .await?;
            tx.commit().await.map_err(db_err)?;
            return Ok(Vec::new());
        }

        if let Some(path) = path.as_ref().filter(|_| commit.is_none()) {
            return Err(CsError::conflict(format!(
                "当前发布版本中没有可执行脚本 {path}"
            )));
        }
        if !has_capacity {
            return Ok(Vec::new());
        }

        let mode = JobExecutionMode::from_str(&mode).map_err(CsError::internal)?;
        let allowed_agents: Vec<String> =
            serde_json::from_str(&raw_agent_ids).map_err(CsError::internal)?;
        let required_labels = parse_labels(&raw_labels)?;
        let eligible = agents
            .iter()
            .filter(|agent| {
                (allowed_agents.is_empty() || allowed_agents.contains(&agent.id.to_string()))
                    && labels_match(&required_labels, &agent.labels)
            })
            .collect::<Vec<_>>();
        if workflow_step_run_id.is_some() && mode == JobExecutionMode::All {
            return Err(CsError::validation("工作流步骤不能配置为全部节点执行"));
        }
        let targets: Vec<Option<String>> = match mode {
            JobExecutionMode::RandomOne | JobExecutionMode::All => {
                let mut eligible = eligible
                    .into_iter()
                    .filter(|agent| {
                        (mode != JobExecutionMode::RandomOne && trigger != TriggerKind::Schedule)
                            || (agent.status == AgentStatus::Online && agent.accepts_tasks)
                    })
                    .map(|agent| agent.id.to_string())
                    .collect::<Vec<_>>();
                if mode == JobExecutionMode::RandomOne && !eligible.is_empty() {
                    let index = (Uuid::new_v4().as_u128() % eligible.len() as u128) as usize;
                    eligible.swap(0, index);
                    eligible.truncate(1);
                }
                if eligible.is_empty() {
                    if trigger == TriggerKind::Schedule {
                        return Ok(Vec::new());
                    }
                    return Err(CsError::conflict(match mode {
                        JobExecutionMode::RandomOne => "没有匹配且在线、接收任务的节点",
                        _ => "没有匹配的执行节点",
                    }));
                }
                eligible.into_iter().map(Some).collect()
            }
        };

        let trigger_id = Uuid::new_v4().to_string();
        let queued_at = to_ts(Utc::now());
        let mut run_ids = Vec::with_capacity(targets.len());
        for target in targets {
            let run_id = Uuid::new_v4();
            sqlx::query("INSERT INTO job_runs
                (workspace_id, id, job_id, status, trigger, queued_at, script_path, script_commit, target_agent_id, trigger_id, workflow_step_run_id)
                VALUES (?, ?, ?, 'queued', ?, ?, ?, ?, ?, ?, ?)")
                .bind(self.ws()?)
                .bind(run_id.to_string())
                .bind(&job_id)
                .bind(trigger.as_str())
                .bind(&queued_at)
                .bind(&path)
                .bind(&commit)
                .bind(target)
                .bind(&trigger_id)
                .bind(workflow_step_run_id.map(|id| id.to_string()))
                .execute(&mut *tx)
                .await
                .map_err(db_err)?;
            run_ids.push(run_id);
        }
        if let Some(step_id) = workflow_step_run_id {
            sqlx::query(
                "UPDATE workflow_run_steps SET status = 'queued', job_run_id = ? WHERE workspace_id = ? AND id = ? AND status = 'waiting'",
            )
            .bind(run_ids[0].to_string())
            .bind(self.ws()?)
            .bind(step_id.to_string())
            .execute(&mut *tx)
            .await
            .map_err(db_err)?;
        }
        tx.commit().await.map_err(db_err)?;
        Ok(run_ids)
    }

    pub async fn get_run(&self, id: Uuid) -> CsResult<JobRun> {
        let sql = format!(
            "SELECT {RUN_COLUMNS}, r.lease_expired, r.log_hash FROM job_runs r \
             LEFT JOIN jobs j ON j.id = r.job_id WHERE r.workspace_id = ? AND r.id = ?"
        );
        let row = sqlx::query(&sql)
            .bind(self.ws()?)
            .bind(id.to_string())
            .fetch_optional(&self.pool)
            .await
            .map_err(db_err)?
            .ok_or_else(|| CsError::not_found(format!("run `{id}` not found")))?;
        let mut run = row_to_run(&row)?;
        if let Some(hash) = row
            .try_get::<Option<String>, _>("log_hash")
            .map_err(db_err)?
        {
            let log = self.run_logs.read(run.job_id, run.id, &hash).await?;
            run.output = log.output;
            run.error = log.error;
            run.stderr = log.stderr;
        } else if row.try_get::<bool, _>("lease_expired").map_err(db_err)? {
            run.error = Some(LEASE_EXPIRED_ERROR.to_owned());
        }
        Ok(run)
    }

    /// Point a seeded `job_runs` row at a log file, mirroring what `finish_run`
    /// does, so tests can exercise the log readers without a real agent.
    #[cfg(test)]
    pub(crate) async fn seed_run_log(
        &self,
        run_id: Uuid,
        output: Option<&str>,
        error: Option<&str>,
        stderr: Option<&str>,
    ) -> CsResult<()> {
        let job_id: String = sqlx::query_scalar("SELECT job_id FROM job_runs WHERE id = ?")
            .bind(run_id.to_string())
            .fetch_one(&self.pool)
            .await
            .map_err(db_err)?;
        let log = EncodedLog::new(output, error, stderr)?;
        let hash = log.as_ref().map(|log| log.hash.clone());
        if let Some(log) = log {
            self.run_logs
                .write(parse_uuid(&job_id)?, run_id, log)
                .await?;
        }
        sqlx::query("UPDATE job_runs SET log_hash = ? WHERE id = ?")
            .bind(hash)
            .bind(run_id.to_string())
            .execute(&self.pool)
            .await
            .map_err(db_err)?;
        Ok(())
    }

    pub async fn list_runs(&self, filter: &RunFilter) -> CsResult<Page<JobRun>> {
        let ws = self.ws()?;
        let mut count_qb = QueryBuilder::<Sqlite>::new(format!(
            "SELECT COUNT(*) FROM job_runs r WHERE r.workspace_id = {ws} AND r.workflow_step_run_id IS NULL"
        ));
        push_run_filters(&mut count_qb, filter);
        let total: i64 = count_qb
            .build_query_scalar()
            .fetch_one(&self.pool)
            .await
            .map_err(db_err)?;

        let mut qb = QueryBuilder::<Sqlite>::new(format!(
            "SELECT {RUN_COLUMNS}, r.lease_expired FROM job_runs r LEFT JOIN jobs j ON j.id = r.job_id WHERE r.workspace_id = {ws} AND r.workflow_step_run_id IS NULL"
        ));
        push_run_filters(&mut qb, filter);
        qb.push(" ORDER BY r.queued_at DESC LIMIT ")
            .push_bind(filter.limit)
            .push(" OFFSET ")
            .push_bind(filter.offset);

        let rows = qb.build().fetch_all(&self.pool).await.map_err(db_err)?;
        let mut items: Vec<JobRun> = rows.iter().map(row_to_run).collect::<CsResult<_>>()?;
        // Run logs are stored out of band, so list rows carry no reason. Without
        // this a run that failed for lack of an agent result looks empty.
        for (run, row) in items.iter_mut().zip(&rows) {
            if row.try_get::<bool, _>("lease_expired").unwrap_or(false) {
                run.error = Some(LEASE_EXPIRED_ERROR.to_owned());
            }
        }
        Ok(Page::new(items, total, filter.limit, filter.offset))
    }

    /// Atomically claim up to `capacity` queued runs for an agent.
    ///
    /// Only jobs that allow the agent and match its labels are considered.
    /// The `status = 'queued'` guard makes concurrent polls safe.
    pub async fn lease_runs(
        &self,
        agent_id: Uuid,
        agent_labels: &Labels,
        capacity: i64,
        reports_runs: bool,
        supports_execution_options: bool,
    ) -> CsResult<Vec<TaskAssignment>> {
        self.lease_runs_with_access(
            agent_id,
            agent_labels,
            LeaseOptions {
                accepts_tasks: true,
                capacity,
                reports_runs,
                supports_execution_options,
            },
        )
        .await
    }

    pub async fn lease_runs_with_access(
        &self,
        agent_id: Uuid,
        agent_labels: &Labels,
        options: LeaseOptions,
    ) -> CsResult<Vec<TaskAssignment>> {
        if !options.accepts_tasks || options.capacity <= 0 {
            return Ok(Vec::new());
        }
        let LeaseOptions {
            capacity,
            reports_runs,
            supports_execution_options,
            ..
        } = options;
        let now = Utc::now();
        let agent_id = agent_id.to_string();
        let agent_labels = labels_to_json(agent_labels)?;
        let eligibility = run_eligibility("r");
        // Runs are leased regardless of script release readiness: the agent
        // checks its local release cache right before execution and fails the
        // run immediately when the version is missing, so failures stay visible
        // instead of being withheld silently.
        let select_sql = format!(
            "SELECT r.id AS run_id, r.job_id, j.name AS job_name, j.command, j.working_dir, \
              j.timeout_secs, j.labels, j.execution, r.script_path, r.script_commit, j.resident
             FROM job_runs r JOIN jobs j ON j.id = r.job_id
             WHERE r.workspace_id = ? AND r.status = 'queued' AND j.deleted_at IS NULL AND {eligibility}
               AND (j.execution IS NULL OR ?)
               AND (r.retry_at IS NULL OR r.retry_at <= ?)
             ORDER BY COALESCE(r.retry_at, r.queued_at) ASC
             LIMIT ?",
        );
        let candidates = sqlx::query(&select_sql)
            .bind(self.ws()?)
            .bind(&agent_id)
            .bind(&agent_id)
            .bind(&agent_labels)
            .bind(supports_execution_options)
            .bind(to_ts(now))
            .bind(capacity.saturating_mul(8).max(capacity))
            .fetch_all(&self.pool)
            .await
            .map_err(db_err)?;

        let eligibility = run_eligibility("job_runs");
        let claim_sql = format!(
            "UPDATE job_runs SET status = 'running', agent_id = ?, started_at = ?, \
              lease_expires_at = ?, last_reported_at = ? WHERE workspace_id = ? AND id = ? AND status = 'queued'
              AND EXISTS (
                   SELECT 1 FROM jobs j WHERE j.id = job_runs.job_id
                     AND j.workspace_id = job_runs.workspace_id AND j.deleted_at IS NULL
                     AND {eligibility}
                     AND (j.execution IS NULL OR ?)
             )"
        );

        let mut tasks = Vec::new();
        for row in candidates {
            if tasks.len() as i64 >= capacity {
                break;
            }

            let job_labels = parse_labels(&row.try_get::<String, _>("labels").map_err(db_err)?)?;
            let run_id: Uuid = parse_uuid(&row.try_get::<String, _>("run_id").map_err(db_err)?)?;
            let job_id: Uuid = parse_uuid(&row.try_get::<String, _>("job_id").map_err(db_err)?)?;

            let timeout_secs: i64 = row.try_get("timeout_secs").map_err(db_err)?;
            let execution = decode_optional_json(&row, "execution")?;
            let deadline = now
                + chrono::Duration::seconds(
                    timeout_secs.clamp(1, MAX_TASK_TIMEOUT_SECS) + RESULT_GRACE_SECS,
                );
            let result = sqlx::query(&claim_sql)
                .bind(&agent_id)
                .bind(to_ts(now))
                .bind(to_ts(deadline))
                .bind(reports_runs.then(|| to_ts(now)))
                .bind(self.ws()?)
                .bind(run_id.to_string())
                .bind(&agent_id)
                .bind(&agent_id)
                .bind(&agent_labels)
                .bind(supports_execution_options)
                .execute(&self.pool)
                .await
                .map_err(db_err)?;

            if result.rows_affected() == 1 {
                if let Some(step_run_id) = sqlx::query_scalar::<_, Option<String>>(
                    "SELECT workflow_step_run_id FROM job_runs WHERE workspace_id = ? AND id = ?",
                )
                .bind(self.ws()?)
                .bind(run_id.to_string())
                .fetch_one(&self.pool)
                .await
                .map_err(db_err)?
                {
                    sqlx::query("UPDATE workflow_run_steps SET status = 'running' WHERE workspace_id = ? AND id = ? AND status = 'queued'")
                        .bind(self.ws()?)
                        .bind(&step_run_id)
                        .execute(&self.pool)
                        .await
                        .map_err(db_err)?;
                    sqlx::query(
                        "UPDATE workflow_runs SET status = 'running', started_at = COALESCE(started_at, ?) WHERE workspace_id = ? AND id = (SELECT workflow_run_id FROM workflow_run_steps WHERE workspace_id = ? AND id = ?)",
                    )
                    .bind(to_ts(now))
                    .bind(self.ws()?)
                    .bind(self.ws()?)
                    .bind(step_run_id)
                    .execute(&self.pool)
                    .await
                    .map_err(db_err)?;
                }
                let script_commit: Option<String> = row.try_get("script_commit").map_err(db_err)?;
                tasks.push(TaskAssignment {
                    run_id,
                    job_id,
                    job_name: row.try_get("job_name").map_err(db_err)?,
                    command: row.try_get("command").map_err(db_err)?,
                    working_dir: row.try_get("working_dir").map_err(db_err)?,
                    timeout_secs,
                    resident: row.try_get::<i64, _>("resident").map_err(db_err)? != 0,
                    execution,
                    runtime: None,
                    labels: job_labels,
                    released_script: script_commit
                        .map(|commit| -> CsResult<_> {
                            Ok(ReleasedScript {
                                commit,
                                path: row.try_get("script_path").map_err(db_err)?,
                            })
                        })
                        .transpose()?,
                });
            }
        }

        Ok(tasks)
    }

    pub async fn pending_release(
        &self,
        agent_id: Uuid,
        labels: &Labels,
        ready: &[String],
    ) -> CsResult<Option<String>> {
        let eligibility = run_eligibility("r");
        let sql = format!("SELECT r.script_commit FROM job_runs r JOIN jobs j ON j.id = r.job_id
            WHERE r.workspace_id = ? AND r.status = 'queued' AND r.script_commit IS NOT NULL AND j.deleted_at IS NULL
            AND {eligibility}
            AND r.script_commit NOT IN (SELECT value FROM json_each(?)) ORDER BY r.queued_at LIMIT 1");
        sqlx::query_scalar(&sql)
            .bind(self.ws()?)
            .bind(agent_id.to_string())
            .bind(agent_id.to_string())
            .bind(labels_to_json(labels)?)
            .bind(serde_json::to_string(ready).map_err(CsError::internal)?)
            .fetch_optional(&self.pool)
            .await
            .map_err(db_err)
    }

    pub async fn release(&self, commit: &str) -> CsResult<Option<ReleaseManifest>> {
        let raw: Option<String> =
            sqlx::query_scalar("SELECT manifest FROM script_releases WHERE commit_id = ?")
                .bind(commit)
                .fetch_optional(&self.pool)
                .await
                .map_err(db_err)?;
        raw.map(|s| serde_json::from_str(&s).map_err(CsError::internal))
            .transpose()
    }

    pub async fn active_release(&self) -> CsResult<Option<ReleaseManifest>> {
        let raw: Option<String> = sqlx::query_scalar(
            "SELECT s.manifest FROM script_publications p
             JOIN script_releases s ON s.commit_id = p.commit_id WHERE p.scope = ?
             ORDER BY p.id DESC LIMIT 1",
        )
        .bind(&self.script_scope)
        .fetch_optional(&self.pool)
        .await
        .map_err(db_err)?;
        raw.map(|s| serde_json::from_str(&s).map_err(CsError::internal))
            .transpose()
    }

    pub async fn publish(&self, manifest: &ReleaseManifest) -> CsResult<Publication> {
        let mut transaction = self.pool.begin().await.map_err(db_err)?;
        let commit = &manifest.version.id;
        let json = serde_json::to_string(manifest).map_err(CsError::internal)?;
        sqlx::query(
            "INSERT INTO script_releases (commit_id, manifest) VALUES (?, ?)
            ON CONFLICT(commit_id) DO NOTHING",
        )
        .bind(commit)
        .bind(json)
        .execute(&mut *transaction)
        .await
        .map_err(db_err)?;
        let published_at = Utc::now();
        let inserted = sqlx::query(
            "INSERT INTO script_publications (commit_id, published_at, scope)
             SELECT ?, ?, ? WHERE ? IS NOT (
                 SELECT commit_id FROM script_publications WHERE scope IS ? ORDER BY id DESC LIMIT 1
             )",
        )
        .bind(commit)
        .bind(to_ts(published_at))
        .bind(&self.script_scope)
        .bind(commit)
        .bind(&self.script_scope)
        .execute(&mut *transaction)
        .await
        .map_err(db_err)?;
        if inserted.rows_affected() == 0 {
            return Err(CsError::conflict("此版本已是当前发布版本"));
        }
        transaction.commit().await.map_err(db_err)?;
        Ok(Publication {
            commit: commit.clone(),
            published_at,
        })
    }

    pub async fn publications(&self) -> CsResult<Vec<Publication>> {
        let rows = sqlx::query(
            "SELECT commit_id, published_at FROM script_publications WHERE scope = ? ORDER BY id DESC LIMIT 100",
        )
        .bind(&self.script_scope)
        .fetch_all(&self.pool)
        .await
        .map_err(db_err)?;
        rows.iter()
            .map(|row| {
                Ok(Publication {
                    commit: row.try_get("commit_id").map_err(db_err)?,
                    published_at: parse_ts(
                        &row.try_get::<String, _>("published_at").map_err(db_err)?,
                    )?,
                })
            })
            .collect()
    }

    pub async fn prune_releases(&self, keep: u32) -> CsResult<()> {
        if keep == 0 {
            return Ok(());
        }
        let mut tx = self
            .pool
            .begin_with("BEGIN IMMEDIATE")
            .await
            .map_err(db_err)?;
        sqlx::query(
            "DELETE FROM script_publications WHERE scope = ? AND commit_id NOT IN (
                 SELECT commit_id FROM script_publications WHERE scope = ?
                 GROUP BY commit_id ORDER BY MAX(id) DESC LIMIT ?
             )",
        )
        .bind(&self.script_scope)
        .bind(&self.script_scope)
        .bind(i64::from(keep))
        .execute(&mut *tx)
        .await
        .map_err(db_err)?;
        sqlx::query(
            "DELETE FROM script_releases WHERE NOT EXISTS (
                SELECT 1 FROM script_publications WHERE commit_id = script_releases.commit_id
             ) AND NOT EXISTS (
                SELECT 1 FROM job_runs WHERE script_commit = script_releases.commit_id
             )",
        )
        .execute(&mut *tx)
        .await
        .map_err(db_err)?;
        tx.commit().await.map_err(db_err)
    }

    pub(crate) async fn release_blob_hashes(&self) -> CsResult<Vec<String>> {
        sqlx::query_scalar(
            "SELECT value ->> '$.sha256' FROM script_releases, json_each(manifest, '$.files')
             UNION SELECT value ->> '$.sha256' FROM script_snapshots, json_each(manifest, '$.files')",
        )
        .fetch_all(&self.pool).await.map_err(db_err)
    }

    pub(crate) async fn workspace_binding_count(&self) -> CsResult<i64> {
        sqlx::query_scalar("SELECT COUNT(*) FROM workspaces")
            .fetch_one(&self.pool)
            .await
            .map_err(db_err)
    }

    pub async fn published_here(&self, id: &str) -> CsResult<bool> {
        sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM script_publications WHERE scope = ? AND commit_id = ?)",
        )
        .bind(&self.script_scope)
        .bind(id)
        .fetch_one(&self.pool)
        .await
        .map_err(db_err)
    }

    pub async fn snapshot(&self, id: Option<&str>) -> CsResult<Option<ReleaseManifest>> {
        let raw: Option<String> = sqlx::query_scalar(
            "SELECT manifest FROM script_snapshots WHERE scope = ? AND (? IS NULL OR version_id = ?)
             ORDER BY seq DESC LIMIT 1",
        )
        .bind(&self.script_scope)
        .bind(id)
        .bind(id)
        .fetch_optional(&self.pool)
        .await
        .map_err(db_err)?;
        raw.map(|s| serde_json::from_str(&s).map_err(CsError::internal))
            .transpose()
    }

    pub async fn save_snapshot(
        &self,
        manifest: &ReleaseManifest,
        parent: Option<&str>,
        message: &str,
        changes: &[ScriptChange],
    ) -> CsResult<()> {
        let result = sqlx::query(
            "INSERT INTO script_snapshots (scope, version_id, manifest, message, changes)
             SELECT ?, ?, ?, ?, ? WHERE (SELECT version_id FROM script_snapshots WHERE scope = ?
                ORDER BY seq DESC LIMIT 1) IS ?",
        )
        .bind(&self.script_scope)
        .bind(&manifest.version.id)
        .bind(serde_json::to_string(manifest).map_err(CsError::internal)?)
        .bind(message)
        .bind(serde_json::to_string(changes).map_err(CsError::internal)?)
        .bind(&self.script_scope)
        .bind(parent)
        .execute(&self.pool)
        .await
        .map_err(db_err)?;
        if result.rows_affected() == 0 {
            return Err(CsError::conflict("快照版本已变化，请重新检查清单"));
        }
        Ok(())
    }

    pub async fn snapshot_history(
        &self,
        path: Option<&str>,
        before: Option<&str>,
    ) -> CsResult<Vec<(GitVersion, Option<ScriptChangeKind>)>> {
        let rows = sqlx::query(
            "SELECT manifest -> '$.version' AS version, message, changed.value ->> '$.kind' AS kind
             FROM script_snapshots s LEFT JOIN json_each(s.changes) changed
                ON changed.value ->> '$.path' = ?
             WHERE s.scope = ? AND (? IS NULL OR changed.value IS NOT NULL)
               AND (? IS NULL OR s.seq < (SELECT seq FROM script_snapshots WHERE scope = s.scope AND version_id = ?))
             ORDER BY s.seq DESC LIMIT 101",
        )
        .bind(path)
        .bind(&self.script_scope)
        .bind(path)
        .bind(before)
        .bind(before)
        .fetch_all(&self.pool)
        .await
        .map_err(db_err)?;
        rows.into_iter()
            .map(|row| {
                let mut version: GitVersion =
                    serde_json::from_str(row.try_get("version").map_err(db_err)?)
                        .map_err(CsError::internal)?;
                version.summary = row.try_get("message").map_err(db_err)?;
                let kind: Option<String> = row.try_get("kind").map_err(db_err)?;
                let kind = kind
                    .map(|s| serde_json::from_value(serde_json::Value::String(s)))
                    .transpose()
                    .map_err(CsError::internal)?;
                Ok((version, kind))
            })
            .collect()
    }

    /// Queue the next attempt when the job policy allows it. The current run
    /// must already be terminal inside the same transaction.
    async fn schedule_retry(
        &self,
        tx: &mut sqlx::Transaction<'_, Sqlite>,
        run_id: Uuid,
        status: RunStatus,
        now: DateTime<Utc>,
    ) -> CsResult<Option<Uuid>> {
        if !matches!(status, RunStatus::Failed | RunStatus::Timeout) {
            return Ok(None);
        }
        let row = sqlx::query(
            "SELECT r.job_id, r.attempt, r.trigger, r.script_path, r.script_commit, \
                    r.target_agent_id, r.trigger_id, r.workflow_step_run_id, \
                    j.retry_policy, j.enabled, j.resident, j.deleted_at
             FROM job_runs r JOIN jobs j ON j.id = r.job_id WHERE r.workspace_id = ? AND r.id = ?",
        )
        .bind(self.ws()?)
        .bind(run_id.to_string())
        .fetch_optional(&mut **tx)
        .await
        .map_err(db_err)?;
        let Some(row) = row else {
            return Ok(None);
        };

        let enabled: bool = row.try_get("enabled").map_err(db_err)?;
        let deleted_at: Option<String> = row.try_get("deleted_at").map_err(db_err)?;
        if !enabled || deleted_at.is_some() {
            return Ok(None);
        }
        let raw: Option<String> = row.try_get("retry_policy").map_err(db_err)?;
        let Some(policy) = raw
            .as_deref()
            .map(serde_json::from_str::<JobRetryPolicy>)
            .transpose()
            .map_err(CsError::internal)?
        else {
            return Ok(None);
        };
        let attempt: i64 = row.try_get("attempt").map_err(db_err)?;
        if !policy.has_retry(attempt) {
            return Ok(None);
        }

        let retry_id = Uuid::new_v4();
        let retry_at = now + chrono::Duration::seconds(policy.delay_after(attempt));
        let workflow_step_run_id: Option<String> =
            row.try_get("workflow_step_run_id").map_err(db_err)?;
        sqlx::query(
            "INSERT INTO job_runs
             (workspace_id, id, job_id, status, trigger, attempt, queued_at, retry_at, script_path,
              script_commit, target_agent_id, trigger_id, workflow_step_run_id)
             VALUES (?, ?, ?, 'queued', ?, ?, ?, ?, ?, ?, ?, ?, ?)",
        )
        .bind(self.ws()?)
        .bind(retry_id.to_string())
        .bind(row.try_get::<String, _>("job_id").map_err(db_err)?)
        .bind(row.try_get::<String, _>("trigger").map_err(db_err)?)
        .bind(attempt + 1)
        .bind(to_ts(now))
        .bind(to_ts(retry_at))
        .bind(
            row.try_get::<Option<String>, _>("script_path")
                .map_err(db_err)?,
        )
        .bind(
            row.try_get::<Option<String>, _>("script_commit")
                .map_err(db_err)?,
        )
        .bind(
            row.try_get::<Option<String>, _>("target_agent_id")
                .map_err(db_err)?,
        )
        .bind(
            row.try_get::<Option<String>, _>("trigger_id")
                .map_err(db_err)?,
        )
        .bind(&workflow_step_run_id)
        .execute(&mut **tx)
        .await
        .map_err(db_err)?;

        if let Some(step_id) = workflow_step_run_id {
            // Keep the workflow alive: the step now points at the new attempt.
            sqlx::query(
                "UPDATE workflow_run_steps SET status = 'queued', job_run_id = ?, \
                 finished_at = NULL WHERE workspace_id = ? AND id = ?",
            )
            .bind(retry_id.to_string())
            .bind(self.ws()?)
            .bind(step_id)
            .execute(&mut **tx)
            .await
            .map_err(db_err)?;
        }
        Ok(Some(retry_id))
    }

    /// Clear the delay of due retries so they become leaseable, and report
    /// whether anything changed so long-polling agents can be woken once.
    pub async fn release_due_retries(&self, now: DateTime<Utc>) -> CsResult<bool> {
        let result = sqlx::query(
            "UPDATE job_runs SET retry_at = NULL WHERE workspace_id = ? AND status = 'queued' \
             AND retry_at IS NOT NULL AND retry_at <= ?",
        )
        .bind(self.ws()?)
        .bind(to_ts(now))
        .execute(&self.pool)
        .await
        .map_err(db_err)?;
        Ok(result.rows_affected() > 0)
    }

    /// Read the shared failure guard threshold; `0` disables it.
    fn auto_disable_limit(&self) -> u32 {
        self.auto_disable_after_failures.load(Ordering::Relaxed)
    }

    /// Share one guard threshold between this store and the runtime settings,
    /// so a change in the console reaches every workspace immediately.
    pub fn share_auto_disable_limit(&mut self, limit: Arc<AtomicU32>) {
        self.auto_disable_after_failures = limit;
    }

    /// Override the guard threshold on a store that is not wired to the
    /// runtime settings, which is how tests exercise the guard directly.
    pub fn set_auto_disable_limit(&self, limit: u32) {
        self.auto_disable_after_failures
            .store(limit, Ordering::Relaxed);
    }

    /// Trailing failed schedule batches of one task, newest first.
    ///
    /// Retries share the parent `trigger_id`, so a batch counts once no matter
    /// how many attempts it took. A batch that is still queued or running is
    /// skipped (it has no verdict yet), while a success or a cancellation ends
    /// the streak — cancelling is a deliberate stop, not a failure.
    async fn consecutive_failed_batches(&self, job_id: Uuid) -> CsResult<u32> {
        let rows: Vec<(String, String)> = sqlx::query_as(
            "SELECT COALESCE(trigger_id, id), status FROM job_runs WHERE workspace_id = ? AND job_id = ? \
             ORDER BY queued_at DESC, id DESC LIMIT 500",
        )
        .bind(self.ws()?)
        .bind(job_id.to_string())
        .fetch_all(&self.pool)
        .await
        .map_err(db_err)?;

        let mut streak = 0;
        let mut index = 0;
        while index < rows.len() {
            let batch = rows[index].0.as_str();
            let mut pending = false;
            let mut succeeded = false;
            let mut cancelled = false;
            let mut failed = false;
            while index < rows.len() && rows[index].0 == batch {
                match rows[index].1.as_str() {
                    "queued" | "running" => pending = true,
                    "succeeded" => succeeded = true,
                    "canceled" => cancelled = true,
                    _ => failed = true,
                }
                index += 1;
            }
            if pending {
                continue;
            }
            if succeeded || cancelled {
                break;
            }
            if failed {
                streak += 1;
            }
        }
        Ok(streak)
    }

    /// Disable a task that keeps failing so a broken schedule stops spinning.
    ///
    /// Called after a run finally fails (no retry pending). Best effort: this is
    /// a safety net and must never turn a finished run into an error.
    async fn auto_disable_failing_job(&self, job_id: Uuid) -> CsResult<()> {
        let limit = self.auto_disable_limit();
        if limit == 0 {
            return Ok(());
        }
        let streak = self.consecutive_failed_batches(job_id).await?;
        if streak < limit {
            return Ok(());
        }
        let result = sqlx::query(
            "UPDATE jobs SET enabled = 0, disable_reason = ?, updated_at = ? \
             WHERE workspace_id = ? AND id = ? AND enabled = 1 AND workflow_owned = 0 AND deleted_at IS NULL",
        )
        .bind(DisableReason::ConsecutiveFailures.as_str())
        .bind(to_ts(Utc::now()))
        .bind(self.ws()?)
        .bind(job_id.to_string())
        .execute(&self.pool)
        .await
        .map_err(db_err)?;
        if result.rows_affected() > 0 {
            tracing::warn!(
                %job_id,
                streak,
                "task disabled after consecutive failed runs"
            );
        }
        Ok(())
    }

    /// Same guard for workflows, evaluated while its run is being settled.
    async fn auto_disable_failing_workflow(
        tx: &mut sqlx::Transaction<'_, Sqlite>,
        workflow_id: &str,
        limit: u32,
    ) -> CsResult<()> {
        if limit == 0 {
            return Ok(());
        }
        let statuses: Vec<String> = sqlx::query_scalar(
            "SELECT status FROM workflow_runs WHERE workflow_id = ? ORDER BY queued_at DESC LIMIT 200",
        )
        .bind(workflow_id)
        .fetch_all(&mut **tx)
        .await
        .map_err(db_err)?;
        let mut streak = 0;
        for status in statuses {
            match status.as_str() {
                "queued" | "running" => continue,
                "failed" => streak += 1,
                _ => break,
            }
        }
        if streak < limit {
            return Ok(());
        }
        let result = sqlx::query(
            "UPDATE workflows SET enabled = 0, disable_reason = ?, updated_at = ? \
             WHERE id = ? AND enabled = 1",
        )
        .bind(DisableReason::ConsecutiveFailures.as_str())
        .bind(to_ts(Utc::now()))
        .bind(workflow_id)
        .execute(&mut **tx)
        .await
        .map_err(db_err)?;
        if result.rows_affected() > 0 {
            tracing::warn!(
                workflow_id,
                streak,
                "workflow disabled after consecutive failed runs"
            );
        }
        Ok(())
    }

    async fn finalize_workflow_step(
        &self,
        tx: &mut sqlx::Transaction<'_, Sqlite>,
        run_id: Uuid,
        status: RunStatus,
        finished_at: &str,
    ) -> CsResult<()> {
        let workflow_step: Option<(String, String)> = sqlx::query_as(
            "SELECT id, workflow_run_id FROM workflow_run_steps WHERE workspace_id = ? AND job_run_id = ?",
        )
        .bind(self.ws()?)
        .bind(run_id.to_string())
        .fetch_optional(&mut **tx)
        .await
        .map_err(db_err)?;
        let Some((step_id, workflow_run_id)) = workflow_step else {
            return Ok(());
        };
        let step_status = if status == RunStatus::Succeeded {
            "succeeded"
        } else {
            "failed"
        };
        sqlx::query(
            "UPDATE workflow_run_steps SET status = ?, finished_at = ? WHERE workspace_id = ? AND id = ?",
        )
        .bind(step_status)
        .bind(finished_at)
        .bind(self.ws()?)
        .bind(&step_id)
            .execute(&mut **tx)
            .await
            .map_err(db_err)?;
        // Downstream skips and the run verdict follow from the whole graph, not
        // from this step alone: sibling branches finish on their own schedule.
        Self::settle_workflow_run(
            tx,
            parse_uuid(&workflow_run_id)?,
            finished_at,
            self.auto_disable_limit(),
        )
        .await
    }

    pub async fn finish_run(&self, result: &TaskResultRequest) -> CsResult<()> {
        self.finish_run_inner(result, false).await
    }

    pub async fn finish_run_once(&self, result: &TaskResultRequest) -> CsResult<()> {
        self.finish_run_inner(result, true).await
    }

    async fn finish_run_inner(&self, result: &TaskResultRequest, retry_safe: bool) -> CsResult<()> {
        let status = match result.status {
            RunStatus::Succeeded | RunStatus::Failed | RunStatus::Timeout | RunStatus::Canceled => {
                result.status
            }
            other => {
                return Err(CsError::validation(format!(
                    "`{other}` is not a terminal run status"
                )))
            }
        };

        let log = EncodedLog::new(
            result.output.as_deref(),
            result.error.as_deref(),
            result.stderr.as_deref(),
        )?;
        let hash = log.as_ref().map(|log| log.hash.as_str());
        let mut tx = self.pool.begin().await.map_err(db_err)?;
        // Claim the result before touching disk, and expose it only after the file is durable.
        let job_id: Option<String> = sqlx::query_scalar(
            "UPDATE job_runs SET status = ?, exit_code = ?, log_hash = ?, output = NULL, error = NULL, \
             duration_ms = ?, finished_at = ?, lease_expires_at = NULL
             WHERE workspace_id = ? AND id = ? AND agent_id = ? AND status = 'running' RETURNING job_id",
        )
        .bind(status.as_str())
        .bind(result.exit_code)
        .bind(hash)
        .bind(result.duration_ms)
        .bind(to_ts(Utc::now()))
        .bind(self.ws()?)
        .bind(result.run_id.to_string())
        .bind(result.agent_id.to_string())
        .fetch_optional(&mut *tx)
        .await
        .map_err(db_err)?;

        if let Some(job_id) = job_id {
            let finished_at = to_ts(Utc::now());
            let retry_scheduled = self
                .schedule_retry(&mut tx, result.run_id, status, Utc::now())
                .await?
                .is_some();
            // Resident tasks share the retry pipeline with normal jobs: a
            // pending retry keeps the task alive (same trigger batch). It only
            // parks on a clean exit, or on a failure nothing will retry.
            if status == RunStatus::Succeeded
                || (!retry_scheduled && matches!(status, RunStatus::Failed | RunStatus::Timeout))
            {
                sqlx::query(
                    "UPDATE jobs SET resident_stopped = 1 WHERE workspace_id = ? AND id = ? AND resident = 1",
                )
                .bind(self.ws()?)
                .bind(&job_id)
                    .execute(&mut *tx)
                    .await
                    .map_err(db_err)?;
            }
            if !retry_scheduled {
                self.finalize_workflow_step(&mut tx, result.run_id, status, &finished_at)
                    .await?;
            }
            if let Some(log) = log {
                self.run_logs
                    .write(parse_uuid(&job_id)?, result.run_id, log)
                    .await?;
            }
            tx.commit().await.map_err(db_err)?;
            // Only a settled failure (no retry pending) moves the streak; the
            // guard is best effort and must not fail the result report.
            if !retry_scheduled && matches!(status, RunStatus::Failed | RunStatus::Timeout) {
                let job_id = parse_uuid(&job_id)?;
                if let Err(err) = self.auto_disable_failing_job(job_id).await {
                    tracing::warn!(%job_id, error = %err, "could not evaluate the failure guard");
                }
            }
            return Ok(());
        }

        if retry_safe {
            let accepted: bool = sqlx::query_scalar(
                "SELECT EXISTS(SELECT 1 FROM job_runs WHERE workspace_id = ? AND id = ? AND agent_id = ? AND status = ? \
                 AND exit_code IS ? AND log_hash IS ? AND lease_expired = 0 AND duration_ms IS ?)",
            )
            .bind(self.ws()?)
            .bind(result.run_id.to_string()).bind(result.agent_id.to_string()).bind(status.as_str())
            .bind(result.exit_code).bind(hash).bind(result.duration_ms)
            .fetch_one(&mut *tx).await.map_err(db_err)?;
            if accepted {
                return Ok(());
            }
        }

        let existing: Option<String> =
            sqlx::query_scalar("SELECT status FROM job_runs WHERE workspace_id = ? AND id = ?")
                .bind(self.ws()?)
                .bind(result.run_id.to_string())
                .fetch_optional(&mut *tx)
                .await
                .map_err(db_err)?;

        match existing {
            Some(status) => Err(CsError::conflict(format!(
                "run `{}` is not running anymore (status: {status})",
                result.run_id
            ))),
            None => Err(CsError::not_found(format!(
                "run `{}` not found",
                result.run_id
            ))),
        }
    }

    pub async fn renew_runs(&self, agent_id: Uuid, run_ids: &[Uuid]) -> CsResult<()> {
        if run_ids.is_empty() {
            return Ok(());
        }
        sqlx::query(
            "UPDATE job_runs SET last_reported_at = ?,
                 lease_expires_at = CASE WHEN EXISTS (
                     SELECT 1 FROM jobs j WHERE j.id = job_runs.job_id AND j.resident = 1
                 ) THEN ? ELSE lease_expires_at END
             WHERE workspace_id = ? AND agent_id = ? AND status = 'running'
               AND id IN (SELECT value FROM json_each(?))",
        )
        .bind(to_ts(Utc::now()))
        .bind(to_ts(
            Utc::now() + chrono::Duration::seconds(MAX_TASK_TIMEOUT_SECS),
        ))
        .bind(self.ws()?)
        .bind(agent_id.to_string())
        .bind(serde_json::to_string(run_ids).map_err(CsError::internal)?)
        .execute(&self.pool)
        .await
        .map_err(db_err)?;
        Ok(())
    }

    /// Return active run IDs that the agent must stop, such as disabled resident jobs.
    pub async fn cancelled_run_ids(&self, agent_id: Uuid, run_ids: &[Uuid]) -> CsResult<Vec<Uuid>> {
        if run_ids.is_empty() {
            return Ok(Vec::new());
        }
        let rows: Vec<String> = sqlx::query_scalar(
            "SELECT requested.value FROM json_each(?) requested
             LEFT JOIN job_runs r ON r.id = requested.value AND r.workspace_id = ? AND r.agent_id = ? AND r.status = 'running'
             LEFT JOIN jobs j ON j.id = r.job_id
             WHERE r.id IS NULL OR (j.resident = 1 AND j.enabled = 0) OR j.deleted_at IS NOT NULL",
        )
        .bind(serde_json::to_string(run_ids).map_err(CsError::internal)?)
        .bind(self.ws()?)
        .bind(agent_id.to_string())
        .fetch_all(&self.pool)
        .await
        .map_err(db_err)?;
        rows.iter().map(|id| parse_uuid(id)).collect()
    }

    /// Fail runs that missed their deadline or are no longer being reported.
    pub async fn expire_leases(&self, now: DateTime<Utc>, offline_secs: i64) -> CsResult<u64> {
        let cutoff = to_ts(now - chrono::Duration::seconds(offline_secs));
        let ids: Vec<String> = sqlx::query_scalar(
            "SELECT id FROM job_runs WHERE workspace_id = ? AND status = 'running' \
             AND (lease_expires_at <= ? OR COALESCE(last_reported_at, started_at) <= ?)",
        )
        .bind(self.ws()?)
        .bind(to_ts(now))
        .bind(&cutoff)
        .fetch_all(&self.pool)
        .await
        .map_err(db_err)?;

        let mut expired = 0;
        for raw_id in ids {
            let run_id = parse_uuid(&raw_id)?;
            let mut tx = self
                .pool
                .begin_with("BEGIN IMMEDIATE")
                .await
                .map_err(db_err)?;
            let result = sqlx::query(
                "UPDATE job_runs SET status = 'failed', lease_expired = 1, finished_at = ?, \
                 lease_expires_at = NULL WHERE workspace_id = ? AND id = ? AND status = 'running'",
            )
            .bind(to_ts(now))
            .bind(self.ws()?)
            .bind(&raw_id)
            .execute(&mut *tx)
            .await
            .map_err(db_err)?;
            if result.rows_affected() == 0 {
                continue;
            }
            let retry_scheduled = self
                .schedule_retry(&mut tx, run_id, RunStatus::Failed, now)
                .await?
                .is_some();
            if !retry_scheduled {
                self.finalize_workflow_step(&mut tx, run_id, RunStatus::Failed, &to_ts(now))
                    .await?;
                // Resident task with no pending retry stops until re-enabled.
                sqlx::query(
                    "UPDATE jobs SET resident_stopped = 1 WHERE workspace_id = ? AND resident = 1 \
                     AND id = (SELECT job_id FROM job_runs WHERE workspace_id = ? AND id = ?)",
                )
                .bind(self.ws()?)
                .bind(self.ws()?)
                .bind(&raw_id)
                .execute(&mut *tx)
                .await
                .map_err(db_err)?;
            }
            let job_id: String =
                sqlx::query_scalar("SELECT job_id FROM job_runs WHERE workspace_id = ? AND id = ?")
                    .bind(self.ws()?)
                    .bind(&raw_id)
                    .fetch_one(&mut *tx)
                    .await
                    .map_err(db_err)?;
            tx.commit().await.map_err(db_err)?;
            if !retry_scheduled {
                let job_id = parse_uuid(&job_id)?;
                if let Err(err) = self.auto_disable_failing_job(job_id).await {
                    tracing::warn!(%job_id, error = %err, "could not evaluate the failure guard");
                }
            }
            expired += 1;
        }
        Ok(expired)
    }

    // ── Agents ──────────────────────────────────────────────────────────────

    /// Register an agent. The node name is the identity, so re-registering the
    /// same name refreshes the existing row instead of creating duplicates even
    /// when the hostname changed — a recreated container gets a new hostname.
    /// Taking over a name that is still online under another hostname logs a
    /// warning: the two processes then share one node record.
    pub async fn register_agent(&self, request: &AgentRegisterRequest) -> CsResult<Uuid> {
        let labels = labels_to_json(&request.labels)?;
        let now = to_ts(Utc::now());
        let name = request.name.trim();

        // The hostname and the status of the row this name already owns are only
        // read to detect a duplicate: two processes sharing a name is a
        // misconfiguration, and the only trace of it would otherwise be the
        // hostname silently flipping in the console.
        let existing: Option<(String, String, String, String)> = sqlx::query_as(
            "SELECT id, hostname, status, last_heartbeat_at FROM agents WHERE name = ?",
        )
        .bind(name)
        .fetch_optional(&self.pool)
        .await
        .map_err(db_err)?;

        if let Some((raw_id, hostname, status, last_heartbeat_at)) = existing {
            let id = parse_uuid(&raw_id)?;
            // Rejecting the registration is not an option: a recreated container
            // comes back with a new hostname while the old row is still online,
            // and that is the normal case. Report it instead, so an operator that
            // started a second node with the same `CS_AGENT_NAME` can see why the
            // two processes share one capacity and steal each other's tasks.
            if takes_over_live_name(&status, &hostname, &request.hostname) {
                tracing::warn!(
                    agent = %name,
                    previous_hostname = %hostname,
                    hostname = %request.hostname,
                    previous_last_heartbeat_at = %last_heartbeat_at,
                    "node name is already in use: another hostname registered while this node \
                     is still online, so both processes now run as the same node"
                );
            }
            sqlx::query(
                "UPDATE agents SET hostname = ?, os = ?, arch = ?, version = ?, protocol_version = ?, \
                 labels = ?, label = ?, capacity = ?, status = 'online', last_heartbeat_at = ?, \
                 online_since = ?, ready_releases = NULL WHERE id = ?",
            )
            .bind(&request.hostname)
            .bind(&request.os)
            .bind(&request.arch)
            .bind(&request.version)
            .bind(request.protocol_version as i64)
            .bind(labels)
            .bind(&request.label)
            .bind(request.capacity.max(1))
            .bind(&now)
            .bind(&now)
            .bind(id.to_string())
            .execute(&self.pool)
            .await
            .map_err(db_err)?;
            // A restart says nothing about the versions it was carrying a moment
            // ago: forget both lists so the console shows "waiting" until the
            // node reports again, instead of a stale failure (or a stale ready)
            // from the previous process.
            sqlx::query(
                "UPDATE workspace_agent_releases SET ready_releases = NULL, \
                 failed_releases = NULL, release_errors = NULL WHERE agent_id = ?",
            )
            .bind(id.to_string())
            .execute(&self.pool)
            .await
            .map_err(db_err)?;
            return Ok(id);
        }

        let id = Uuid::new_v4();
        sqlx::query(
            "INSERT INTO agents (id, name, hostname, os, arch, version, protocol_version, labels, \
             label, capacity, status, last_heartbeat_at, online_since, registered_at) \
             VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, 'online', ?, ?, ?)",
        )
        .bind(id.to_string())
        .bind(name)
        .bind(&request.hostname)
        .bind(&request.os)
        .bind(&request.arch)
        .bind(&request.version)
        .bind(request.protocol_version as i64)
        .bind(labels)
        .bind(&request.label)
        .bind(request.capacity.max(1))
        .bind(&now)
        .bind(&now)
        .bind(&now)
        .execute(&self.pool)
        .await
        .map_err(db_err)?;

        Ok(id)
    }

    async fn remap_legacy_agent(&self, old_id: Uuid, new_id: Uuid) -> CsResult<()> {
        let old = old_id.to_string();
        let new = new_id.to_string();
        let mut tx = self
            .pool
            .begin_with("BEGIN IMMEDIATE")
            .await
            .map_err(db_err)?;
        sqlx::query(
            "UPDATE jobs SET agent_ids = (
                 SELECT json_group_array(value) FROM (
                     SELECT DISTINCT CASE WHEN value = ? THEN ? ELSE value END AS value
                     FROM json_each(jobs.agent_ids)
                 )
             ) WHERE EXISTS (SELECT 1 FROM json_each(jobs.agent_ids) WHERE value = ?)",
        )
        .bind(&old)
        .bind(&new)
        .bind(&old)
        .execute(&mut *tx)
        .await
        .map_err(db_err)?;
        sqlx::query("UPDATE job_runs SET agent_id = ? WHERE agent_id = ?")
            .bind(&new)
            .bind(&old)
            .execute(&mut *tx)
            .await
            .map_err(db_err)?;
        sqlx::query("UPDATE job_runs SET target_agent_id = ? WHERE target_agent_id = ?")
            .bind(&new)
            .bind(&old)
            .execute(&mut *tx)
            .await
            .map_err(db_err)?;
        tx.commit().await.map_err(db_err)
    }

    /// Collapse duplicate agent rows left behind by the old `name` + `hostname`
    /// identity, so one name always maps to one node.
    ///
    /// The surviving row is the one that is online, or most recently heard
    /// from. References held by the dropped rows are moved to the survivor in
    /// every workspace database before the rows are removed.
    pub async fn merge_agents_by_name(&self, workspaces: &[Store]) -> CsResult<()> {
        let rows: Vec<(String, String)> = sqlx::query_as(
            "SELECT id, name FROM agents ORDER BY name ASC, (status = 'online') DESC, \
             last_heartbeat_at DESC, registered_at ASC",
        )
        .fetch_all(&self.pool)
        .await
        .map_err(db_err)?;

        let mut kept: Option<(String, Uuid)> = None;
        for (raw_id, name) in rows {
            let id = parse_uuid(&raw_id)?;
            let duplicate = kept.as_ref().is_some_and(|(current, _)| current == &name);
            if !duplicate {
                kept = Some((name, id));
                continue;
            }
            let Some(survivor) = kept.as_ref().map(|(_, id)| *id) else {
                continue;
            };
            for workspace in workspaces {
                workspace.remap_legacy_agent(id, survivor).await?;
                workspace.delete_workspace_agent_release(id).await?;
            }
            self.remap_console_agent_grant(id, survivor).await?;
            sqlx::query("DELETE FROM agents WHERE id = ?")
                .bind(id.to_string())
                .execute(&self.pool)
                .await
                .map_err(db_err)?;
        }
        ensure_agent_identity_index(&self.pool).await
    }

    pub async fn remap_console_agent_grant(&self, old_id: Uuid, new_id: Uuid) -> CsResult<()> {
        sqlx::query(
            "UPDATE console_users SET agent_ids = (
                 SELECT json_group_array(value) FROM (
                     SELECT DISTINCT CASE WHEN value = ? THEN ? ELSE value END AS value
                     FROM json_each(console_users.agent_ids)
                 )
             ) WHERE EXISTS (SELECT 1 FROM json_each(console_users.agent_ids) WHERE value = ?)",
        )
        .bind(old_id.to_string())
        .bind(new_id.to_string())
        .bind(old_id.to_string())
        .execute(&self.pool)
        .await
        .map_err(db_err)?;
        Ok(())
    }

    pub async fn record_agent_contact(&self, id: Uuid) -> CsResult<()> {
        let now = to_ts(Utc::now());
        let result = sqlx::query(
            "UPDATE agents SET status = 'online',
             online_since = CASE WHEN status = 'offline' THEN ? ELSE online_since END,
             last_heartbeat_at = ? WHERE id = ?",
        )
        .bind(&now)
        .bind(&now)
        .bind(id.to_string())
        .execute(&self.pool)
        .await
        .map_err(db_err)?;

        if result.rows_affected() == 0 {
            return Err(CsError::not_found(format!(
                "agent `{id}` is not registered"
            )));
        }
        Ok(())
    }

    pub async fn update_agent_registration(
        &self,
        id: Uuid,
        request: &AgentRegisterRequest,
    ) -> CsResult<()> {
        let now = to_ts(Utc::now());
        let result = sqlx::query(
            "UPDATE agents SET hostname = ?, os = ?, arch = ?, version = ?, labels = ?, label = ?,
                 capacity = ?, status = 'online',
                 online_since = CASE WHEN status = 'offline' THEN ? ELSE online_since END,
                 last_heartbeat_at = ? WHERE id = ?",
        )
        .bind(&request.hostname)
        .bind(&request.os)
        .bind(&request.arch)
        .bind(&request.version)
        .bind(labels_to_json(&request.labels)?)
        .bind(&request.label)
        .bind(request.capacity.max(1))
        .bind(&now)
        .bind(&now)
        .bind(id.to_string())
        .execute(&self.pool)
        .await
        .map_err(db_err)?;
        if result.rows_affected() == 0 {
            return Err(CsError::not_found(format!(
                "agent `{id}` is not registered"
            )));
        }
        Ok(())
    }

    /// Record the protocol a node reported, even when the request is rejected,
    /// so the console can flag agents that need an upgrade.
    pub async fn record_agent_protocol(&self, id: Uuid, protocol_version: u32) -> CsResult<()> {
        sqlx::query("UPDATE agents SET protocol_version = ? WHERE id = ?")
            .bind(protocol_version as i64)
            .bind(id.to_string())
            .execute(&self.pool)
            .await
            .map_err(db_err)?;
        Ok(())
    }

    /// Store what a node reports about published script versions.
    ///
    /// Returns the commits that are failing now but were not failing in the
    /// previous report, so the caller can log a failure once instead of on
    /// every contact.
    pub async fn record_workspace_agent_contact(
        &self,
        id: Uuid,
        ready: Option<&[String]>,
        failed: Option<&[String]>,
        errors: Option<&BTreeMap<String, String>>,
        reports: Option<bool>,
    ) -> CsResult<Vec<String>> {
        let json = |ids: Option<&[String]>| {
            ids.map(serde_json::to_string)
                .transpose()
                .map_err(CsError::internal)
        };
        let previous: Option<String> = sqlx::query_scalar(
            "SELECT failed_releases FROM workspace_agent_releases \
             WHERE workspace_id = ? AND agent_id = ?",
        )
        .bind(self.ws()?)
        .bind(id.to_string())
        .fetch_optional(&self.pool)
        .await
        .map_err(db_err)?;
        let newly_failed = match failed {
            Some(current) => {
                let before: Vec<String> = previous
                    .as_deref()
                    .and_then(|raw| serde_json::from_str(raw).ok())
                    .unwrap_or_default();
                current
                    .iter()
                    .filter(|commit| !before.contains(commit))
                    .cloned()
                    .collect()
            }
            None => Vec::new(),
        };
        let reported_at = to_ts(Utc::now());
        sqlx::query(
            "INSERT INTO workspace_agent_releases (workspace_id, agent_id, ready_releases, failed_releases, release_errors, local_release, reported_at, reports_releases)
             VALUES (?, ?, ?, ?, ?, ?, ?, ?) ON CONFLICT(workspace_id, agent_id) DO UPDATE SET
                ready_releases = CASE WHEN ? THEN excluded.ready_releases ELSE workspace_agent_releases.ready_releases END,
                failed_releases = CASE WHEN ? THEN excluded.failed_releases ELSE workspace_agent_releases.failed_releases END,
                release_errors = CASE WHEN ? THEN excluded.release_errors ELSE workspace_agent_releases.release_errors END,
                local_release = COALESCE(excluded.local_release, workspace_agent_releases.local_release),
                reported_at = CASE WHEN ? THEN excluded.reported_at ELSE workspace_agent_releases.reported_at END,
                reports_releases = COALESCE(?, workspace_agent_releases.reports_releases)",
        )
        .bind(self.ws()?)
        .bind(id.to_string())
        .bind(json(ready)?)
        .bind(json(failed)?)
        .bind(
            errors
                .map(serde_json::to_string)
                .transpose()
                .map_err(CsError::internal)?,
        )
        .bind(ready.and_then(|ids| ids.first()))
        .bind(&reported_at)
        .bind(reports.unwrap_or(false))
        .bind(ready.is_some())
        .bind(failed.is_some())
        // Reasons travel with the id list: a node that clears it also clears them.
        .bind(failed.is_some())
        .bind(ready.is_some())
        .bind(reports)
        .execute(&self.pool)
        .await
        .map_err(db_err)?;
        Ok(newly_failed)
    }

    pub async fn delete_workspace_agent_release(&self, id: Uuid) -> CsResult<()> {
        sqlx::query("DELETE FROM workspace_agent_releases WHERE workspace_id = ? AND agent_id = ?")
            .bind(self.ws()?)
            .bind(id.to_string())
            .execute(&self.pool)
            .await
            .map_err(db_err)?;
        Ok(())
    }

    pub async fn current_release_id(&self) -> CsResult<Option<String>> {
        sqlx::query_scalar(
            "SELECT commit_id FROM script_publications WHERE scope = ? ORDER BY id DESC LIMIT 1",
        )
        .bind(&self.script_scope)
        .fetch_optional(&self.pool)
        .await
        .map_err(db_err)
    }

    pub async fn get_agent(&self, id: Uuid) -> CsResult<Agent> {
        let sql = format!("SELECT {AGENT_COLUMNS} FROM agents WHERE id = ?");
        let row = sqlx::query(&sql)
            .bind(id.to_string())
            .fetch_optional(&self.pool)
            .await
            .map_err(db_err)?
            .ok_or_else(|| CsError::not_found(format!("agent `{id}` is not registered")))?;
        row_to_agent(&row)
    }

    /// Look an agent up by its identity, the node name.
    ///
    /// The hostname is descriptive only: a container that is recreated comes
    /// back with a new hostname but is still the same node.
    pub async fn find_agent_by_name(&self, name: &str) -> CsResult<Option<Agent>> {
        let sql = format!("SELECT {AGENT_COLUMNS} FROM agents WHERE name = ?");
        let row = sqlx::query(&sql)
            .bind(name)
            .fetch_optional(&self.pool)
            .await
            .map_err(db_err)?;
        row.as_ref().map(row_to_agent).transpose()
    }

    pub async fn list_agents(&self) -> CsResult<Vec<AgentOverview>> {
        // The workspace id is an i64, so splicing it in avoids positional binds
        // that the CTE and the correlated subquery would otherwise number.
        let ws = self.ws()?;
        let sql = format!(
            "WITH active AS (SELECT commit_id FROM script_publications WHERE scope = ? ORDER BY id DESC LIMIT 1)
             SELECT {AGENT_COLUMNS}, active.commit_id AS release_id, wr.local_release AS local_id,
                    COALESCE(wr.reports_releases, 0) AS reports_releases,
                    EXISTS (SELECT 1 FROM json_each(wr.ready_releases) WHERE value = active.commit_id) AS is_ready,
                    EXISTS (SELECT 1 FROM json_each(wr.failed_releases) WHERE value = active.commit_id) AS failed,
                    (SELECT json_extract(wr.release_errors, '$.' || active.commit_id)) AS failure_error,
                    wr.reported_at AS reported_at,
                    local.manifest ->> '$.version.summary' AS local_summary,
                    (SELECT COUNT(*) FROM job_runs r
                      WHERE r.workspace_id = {ws} AND r.agent_id = agents.id AND r.status = 'running') AS running_count,
                    (SELECT published_at FROM script_publications WHERE commit_id = local.commit_id
                        ORDER BY id LIMIT 1) AS local_published_at
             FROM agents LEFT JOIN active ON 1 = 1
             LEFT JOIN workspace_agent_releases wr
                    ON wr.agent_id = agents.id AND wr.workspace_id = {ws}
             LEFT JOIN script_releases local ON local.commit_id = wr.local_release
             ORDER BY last_heartbeat_at DESC"
        );
        let rows = sqlx::query(&sql)
            .bind(&self.script_scope)
            .fetch_all(&self.pool)
            .await
            .map_err(db_err)?;
        rows.iter()
            .map(|row| {
                let agent = row_to_agent(row)?;
                let version_id: Option<String> = row.try_get("release_id").map_err(db_err)?;
                let reports: bool = row.try_get("reports_releases").map_err(db_err)?;
                let failed: bool = row.try_get("failed").map_err(db_err)?;
                let ready: bool = row.try_get("is_ready").map_err(db_err)?;
                let reported_at = parse_optional_ts(row.try_get("reported_at").map_err(db_err)?)?;
                let status = agent_release_status(reports, ready, failed);
                // Only a failure carries a reason; a stale one must not leak
                // into a chip that reads "ready".
                let error = match status {
                    AgentReleaseStatus::Failed => row.try_get("failure_error").map_err(db_err)?,
                    _ => None,
                };
                let script_release = version_id.map(|version_id| AgentScriptRelease {
                    version_id,
                    status,
                    reported_at,
                    error,
                });
                let local_id: Option<String> = row.try_get("local_id").map_err(db_err)?;
                let published_at: Option<String> =
                    row.try_get("local_published_at").map_err(db_err)?;
                let local_script_release = match (local_id, published_at) {
                    (Some(version_id), Some(published_at)) => Some(AgentLocalScriptRelease {
                        version_id,
                        published_at: parse_ts(&published_at)?,
                        summary: row.try_get("local_summary").map_err(db_err)?,
                    }),
                    _ => None,
                };
                Ok(AgentOverview {
                    protocol_outdated: agent.protocol_version < AGENT_PROTOCOL_VERSION,
                    agent,
                    running_count: row.try_get("running_count").map_err(db_err)?,
                    capacity_override: None,
                    script_release,
                    local_script_release,
                })
            })
            .collect()
    }

    pub async fn workspace_agent_release_overviews(
        &self,
    ) -> CsResult<BTreeMap<Uuid, (Option<AgentScriptRelease>, Option<AgentLocalScriptRelease>)>>
    {
        let rows = sqlx::query(
            "WITH active AS (SELECT commit_id FROM script_publications WHERE scope = ? ORDER BY id DESC LIMIT 1)
             SELECT wr.agent_id, active.commit_id AS release_id, wr.local_release AS local_id,
                    COALESCE(wr.reports_releases, 0) AS reports_releases,
                    EXISTS (SELECT 1 FROM json_each(wr.ready_releases) WHERE value = active.commit_id) AS is_ready,
                    EXISTS (SELECT 1 FROM json_each(wr.failed_releases) WHERE value = active.commit_id) AS failed,
                    (SELECT json_extract(wr.release_errors, '$.' || active.commit_id)) AS failure_error,
                    wr.reported_at AS reported_at,
                    local.manifest ->> '$.version.summary' AS local_summary,
                    (SELECT published_at FROM script_publications WHERE commit_id = local.commit_id ORDER BY id LIMIT 1) AS local_published_at
             FROM workspace_agent_releases wr LEFT JOIN active ON 1 = 1
             LEFT JOIN script_releases local ON local.commit_id = wr.local_release
             WHERE wr.workspace_id = ?",
        )
        .bind(&self.script_scope)
        .bind(self.ws()?)
        .fetch_all(&self.pool)
        .await
        .map_err(db_err)?;
        rows.iter()
            .map(|row| {
                let agent_id = parse_uuid(&row.try_get::<String, _>("agent_id").map_err(db_err)?)?;
                let release_id: Option<String> = row.try_get("release_id").map_err(db_err)?;
                let reports: bool = row.try_get("reports_releases").map_err(db_err)?;
                let failed: bool = row.try_get("failed").map_err(db_err)?;
                let ready: bool = row.try_get("is_ready").map_err(db_err)?;
                let reported_at = parse_optional_ts(row.try_get("reported_at").map_err(db_err)?)?;
                let status = agent_release_status(reports, ready, failed);
                // Only a failure carries a reason; a stale one must not leak
                // into a chip that reads "ready".
                let error = match status {
                    AgentReleaseStatus::Failed => row.try_get("failure_error").map_err(db_err)?,
                    _ => None,
                };
                let script_release = release_id.map(|version_id| AgentScriptRelease {
                    version_id,
                    status,
                    reported_at,
                    error,
                });
                let local_id: Option<String> = row.try_get("local_id").map_err(db_err)?;
                let published_at: Option<String> =
                    row.try_get("local_published_at").map_err(db_err)?;
                let local_release = match (local_id, published_at) {
                    (Some(version_id), Some(published_at)) => Some(AgentLocalScriptRelease {
                        version_id,
                        published_at: parse_ts(&published_at)?,
                        summary: row.try_get("local_summary").map_err(db_err)?,
                    }),
                    _ => None,
                };
                Ok((agent_id, (script_release, local_release)))
            })
            .collect()
    }

    pub async fn running_agent_counts(&self) -> CsResult<BTreeMap<Uuid, i64>> {
        let rows: Vec<(String, i64)> = sqlx::query_as(
            "SELECT agent_id, COUNT(*) FROM job_runs \
             WHERE workspace_id = ? AND status = 'running' AND agent_id IS NOT NULL GROUP BY agent_id",
        )
        .bind(self.ws()?)
        .fetch_all(&self.pool)
        .await
        .map_err(db_err)?;
        rows.into_iter()
            .map(|(id, count)| Ok((parse_uuid(&id)?, count)))
            .collect()
    }

    /// Capacity override for a node, keyed by its name like the node identity.
    pub async fn agent_capacity_override(&self, name: &str) -> CsResult<Option<u32>> {
        sqlx::query_scalar("SELECT capacity FROM agent_capacity_overrides WHERE name = ?")
            .bind(name)
            .fetch_optional(&self.pool)
            .await
            .map_err(db_err)
    }

    pub async fn agent_capacity_overrides(&self) -> CsResult<BTreeMap<String, u32>> {
        let rows: Vec<(String, u32)> =
            sqlx::query_as("SELECT name, capacity FROM agent_capacity_overrides")
                .fetch_all(&self.pool)
                .await
                .map_err(db_err)?;
        Ok(rows.into_iter().collect())
    }

    pub async fn set_agent_capacity_override(
        &self,
        agent: &Agent,
        capacity: Option<u32>,
    ) -> CsResult<()> {
        let query = match capacity {
            Some(capacity) => sqlx::query(
                "INSERT INTO agent_capacity_overrides (name, hostname, capacity) VALUES (?, ?, ?)
                 ON CONFLICT (name) DO UPDATE SET
                    capacity = excluded.capacity,
                    hostname = excluded.hostname",
            )
            .bind(&agent.name)
            .bind(&agent.hostname)
            .bind(capacity),
            None => {
                sqlx::query("DELETE FROM agent_capacity_overrides WHERE name = ?").bind(&agent.name)
            }
        };
        query.execute(&self.pool).await.map_err(db_err)?;
        Ok(())
    }

    pub async fn set_agent_accepts_tasks(&self, id: Uuid, accepts_tasks: bool) -> CsResult<()> {
        let result = sqlx::query("UPDATE agents SET accepts_tasks = ? WHERE id = ?")
            .bind(accepts_tasks)
            .bind(id.to_string())
            .execute(&self.pool)
            .await
            .map_err(db_err)?;
        if result.rows_affected() == 0 {
            return Err(CsError::not_found(format!("agent `{id}` not found")));
        }
        Ok(())
    }

    pub async fn check_agent_offline(&self, id: Uuid) -> CsResult<()> {
        let status: Option<String> = sqlx::query_scalar("SELECT status FROM agents WHERE id = ?")
            .bind(id.to_string())
            .fetch_optional(&self.pool)
            .await
            .map_err(db_err)?;
        match status.as_deref() {
            Some("offline") => Ok(()),
            Some(_) => Err(CsError::conflict(
                "请先停止 Agent，等待节点显示离线后再清理",
            )),
            None => Err(CsError::not_found(format!("agent `{id}` not found"))),
        }
    }

    pub async fn check_agent_retirement(&self, id: Uuid) -> CsResult<()> {
        let raw_id = id.to_string();
        let (running, bound): (bool, bool) = sqlx::query_as(
            "SELECT (EXISTS (SELECT 1 FROM job_runs r WHERE r.agent_id = ? AND r.status = 'running') OR
                 EXISTS (SELECT 1 FROM job_runs r WHERE r.target_agent_id = ? AND r.status = 'queued')),
                (EXISTS (SELECT 1 FROM jobs j, json_each(j.agent_ids) candidate
                         WHERE candidate.value = ? AND j.deleted_at IS NULL AND j.workflow_owned = 0)
                 OR EXISTS (SELECT 1 FROM workflow_steps s, json_each(json_extract(s.definition, '$.agentIds')) candidate
                            WHERE candidate.value = ?))",
        )
        .bind(&raw_id)
        .bind(&raw_id)
        .bind(&raw_id)
        .bind(&raw_id)
        .fetch_optional(&self.pool)
        .await
        .map_err(db_err)?
        .ok_or_else(|| CsError::internal("agent retirement check returned no row"))?;
        if running {
            return Err(CsError::conflict(
                "节点仍有未完成的执行，请等待执行结束后再清理",
            ));
        }
        if bound {
            return Err(CsError::conflict(
                "仍有任务绑定此节点，请先修改任务或工作流步骤的候选节点",
            ));
        }
        Ok(())
    }

    pub async fn delete_retired_agent(&self, id: Uuid) -> CsResult<()> {
        // Serialize the checks and deletion with heartbeats, claims and job edits.
        let mut tx = self
            .pool
            .begin_with("BEGIN IMMEDIATE")
            .await
            .map_err(db_err)?;
        let id = id.to_string();
        let (offline, running, bound): (bool, bool, bool) = sqlx::query_as(
            "SELECT status = 'offline',
                (EXISTS (SELECT 1 FROM job_runs r WHERE r.agent_id = a.id AND r.status = 'running') OR
                 EXISTS (SELECT 1 FROM job_runs r WHERE r.target_agent_id = a.id AND r.status = 'queued')),
                (EXISTS (SELECT 1 FROM jobs j, json_each(j.agent_ids) candidate
                         WHERE candidate.value = a.id AND j.deleted_at IS NULL AND j.workflow_owned = 0)
                 OR EXISTS (SELECT 1 FROM workflow_steps s, json_each(json_extract(s.definition, '$.agentIds')) candidate
                            WHERE candidate.value = a.id))
             FROM agents a WHERE a.id = ?",
        )
        .bind(&id)
        .fetch_optional(&mut *tx)
        .await
        .map_err(db_err)?
        .ok_or_else(|| CsError::not_found(format!("agent `{id}` not found")))?;
        if !offline {
            return Err(CsError::conflict(
                "请先停止 Agent，等待节点显示离线后再清理",
            ));
        }
        if running {
            return Err(CsError::conflict(
                "节点仍有未完成的执行，请等待执行结束后再清理",
            ));
        }
        if bound {
            return Err(CsError::conflict(
                "仍有任务绑定此节点，请先修改任务或工作流步骤的候选节点",
            ));
        }
        sqlx::query("DELETE FROM agents WHERE id = ?")
            .bind(&id)
            .execute(&mut *tx)
            .await
            .map_err(db_err)?;
        tx.commit().await.map_err(db_err)?;
        Ok(())
    }

    pub async fn mark_stale_agents(&self, now: DateTime<Utc>, offline_secs: i64) -> CsResult<u64> {
        let cutoff = to_ts(now - chrono::Duration::seconds(offline_secs));
        let result = sqlx::query(
            "UPDATE agents SET status = 'offline' \
             WHERE status = 'online' AND last_heartbeat_at < ?",
        )
        .bind(cutoff)
        .execute(&self.pool)
        .await
        .map_err(db_err)?;
        Ok(result.rows_affected())
    }

    // ── Dashboard ───────────────────────────────────────────────────────────

    pub async fn dashboard_summary(
        &self,
        queued_after: Option<DateTime<Utc>>,
    ) -> CsResult<DashboardSummary> {
        let queued_after = queued_after.map(to_ts);
        // The workspace id is an i64, so splicing it in keeps this many-subquery
        // statement readable without ten positional binds.
        let ws = self.ws()?;
        let row = sqlx::query(&format!(
            "SELECT
                (SELECT COUNT(*) FROM jobs WHERE workspace_id = {ws} AND workflow_owned = 0 AND deleted_at IS NULL) AS jobs_total,
                (SELECT COUNT(*) FROM jobs WHERE workspace_id = {ws} AND workflow_owned = 0 AND deleted_at IS NULL AND enabled = 1) AS jobs_enabled,
                0 AS agents_total,
                0 AS agents_online,
                (SELECT COUNT(*) FROM job_runs
                  WHERE workspace_id = {ws} AND (? IS NULL OR queued_at >= ?)) AS runs_count,
                (SELECT COUNT(*) FROM job_runs
                  WHERE workspace_id = {ws} AND (? IS NULL OR queued_at >= ?) AND status = 'succeeded') AS runs_succeeded,
                (SELECT COUNT(*) FROM job_runs
                  WHERE workspace_id = {ws} AND (? IS NULL OR queued_at >= ?) AND status = 'failed') AS runs_failed,
                (SELECT COUNT(*) FROM job_runs
                  WHERE workspace_id = {ws} AND (? IS NULL OR queued_at >= ?) AND status = 'timeout') AS runs_timeout,
                (SELECT COUNT(*) FROM job_runs
                  WHERE workspace_id = {ws} AND status = 'queued') AS runs_queued,
                (SELECT COUNT(*) FROM job_runs
                  WHERE workspace_id = {ws} AND status = 'running') AS runs_running,
                (SELECT COUNT(*) FROM job_runs
                  WHERE workspace_id = {ws} AND (? IS NULL OR queued_at >= ?) AND status = 'canceled') AS runs_canceled",
        ))
        .bind(&queued_after)
        .bind(&queued_after)
        .bind(&queued_after)
        .bind(&queued_after)
        .bind(&queued_after)
        .bind(&queued_after)
        .bind(&queued_after)
        .bind(&queued_after)
        .bind(&queued_after)
        .bind(&queued_after)
        .fetch_one(&self.pool)
        .await
        .map_err(db_err)?;

        let slow_task_rows = sqlx::query(&format!(
            "SELECT j.name AS job_name, AVG(r.duration_ms) AS average_duration_ms,
                    MAX(r.duration_ms) AS max_duration_ms, COUNT(*) AS run_count
             FROM job_runs r JOIN jobs j ON j.id = r.job_id
             WHERE r.workspace_id = {ws} AND (? IS NULL OR r.queued_at >= ?) AND r.duration_ms IS NOT NULL
             GROUP BY r.job_id, j.name
             ORDER BY average_duration_ms DESC, max_duration_ms DESC, run_count DESC, j.name ASC
             LIMIT 5",
        ))
        .bind(&queued_after)
        .bind(&queued_after)
        .fetch_all(&self.pool)
        .await
        .map_err(db_err)?;
        let slow_tasks = slow_task_rows
            .iter()
            .map(|row| {
                Ok(DashboardSlowTask {
                    job_name: row.try_get("job_name").map_err(db_err)?,
                    average_duration_ms: row.try_get("average_duration_ms").map_err(db_err)?,
                    max_duration_ms: row.try_get("max_duration_ms").map_err(db_err)?,
                    runs: row.try_get("run_count").map_err(db_err)?,
                })
            })
            .collect::<CsResult<Vec<_>>>()?;

        let jobs_total: i64 = row.try_get("jobs_total").map_err(db_err)?;
        let jobs_enabled: i64 = row.try_get("jobs_enabled").map_err(db_err)?;
        let agents_total: i64 = row.try_get("agents_total").map_err(db_err)?;
        let agents_online: i64 = row.try_get("agents_online").map_err(db_err)?;
        let runs_count: i64 = row.try_get("runs_count").map_err(db_err)?;
        let runs_succeeded: i64 = row.try_get("runs_succeeded").map_err(db_err)?;
        let runs_failed: i64 = row.try_get("runs_failed").map_err(db_err)?;
        let runs_timeout: i64 = row.try_get("runs_timeout").map_err(db_err)?;
        let runs_queued: i64 = row.try_get("runs_queued").map_err(db_err)?;
        let runs_running: i64 = row.try_get("runs_running").map_err(db_err)?;
        let runs_canceled: i64 = row.try_get("runs_canceled").map_err(db_err)?;
        let finished = runs_succeeded + runs_failed + runs_timeout;
        let success_rate = if finished > 0 {
            runs_succeeded as f64 / finished as f64 * 100.0
        } else {
            0.0
        };

        Ok(DashboardSummary {
            jobs_total,
            jobs_enabled,
            agents_total,
            agents_online,
            runs_count,
            runs_succeeded,
            runs_failed,
            runs_timeout,
            runs_queued,
            runs_running,
            runs_canceled,
            success_rate,
            slow_tasks,
        })
    }
}

// ── Helpers ─────────────────────────────────────────────────────────────────

fn job_eligibility(agent_id: &str, labels: &str) -> String {
    format!(
        "(json_array_length(j.agent_ids) = 0 OR EXISTS (
        SELECT 1 FROM json_each(j.agent_ids) AS candidate WHERE candidate.value = {agent_id}
    )) AND NOT EXISTS (
        SELECT 1 FROM json_each(j.labels) AS required WHERE NOT EXISTS (
            SELECT 1 FROM json_each({labels}) AS available
            WHERE available.key = required.key AND available.value = required.value
        )
    )"
    )
}

fn labels_match(required: &Labels, available: &Labels) -> bool {
    required.iter().all(|(key, value)| {
        available
            .get(key)
            .is_some_and(|candidate| candidate == value)
    })
}

// Bind target ID, eligible agent ID and agent labels in that order.
fn run_eligibility(run: &str) -> String {
    let eligibility = job_eligibility("?", "?");
    format!("({run}.target_agent_id = ? OR ({run}.target_agent_id IS NULL AND ({eligibility})))")
}

/// Whether this registration takes a node name over from a node that is still
/// online somewhere else.
///
/// A recreated container does exactly that with a new hostname, so this cannot
/// reject the registration — it is the signal the log warning is built on.
fn takes_over_live_name(existing_status: &str, existing_hostname: &str, hostname: &str) -> bool {
    existing_status == "online" && existing_hostname != hostname
}

fn push_run_filters(qb: &mut QueryBuilder<'_, Sqlite>, filter: &RunFilter) {
    if let Some(queued_after) = filter.queued_after {
        qb.push(" AND r.queued_at >= ")
            .push_bind(to_ts(queued_after));
    }
    if let Some(job_id) = filter.job_id {
        qb.push(" AND r.job_id = ").push_bind(job_id.to_string());
    }
    if let Some(agent_id) = filter.agent_id {
        qb.push(" AND (r.agent_id = ")
            .push_bind(agent_id.to_string())
            .push(" OR (r.status = 'queued' AND r.target_agent_id = ")
            .push_bind(agent_id.to_string())
            .push("))");
    }
    if let Some(status) = filter.status {
        qb.push(" AND r.status = ")
            .push_bind(status.as_str().to_owned());
    }
    if let Some(resident) = filter.resident {
        // Subquery keeps the count query join-free while still filtering by job kind.
        qb.push(" AND r.job_id IN (SELECT id FROM jobs WHERE resident = ")
            .push_bind(i64::from(resident))
            .push(")");
    }
}

fn row_to_job(row: &SqliteRow) -> CsResult<Job> {
    let working_dir: Option<String> = row.try_get("working_dir").map_err(db_err)?;
    let agent_ids: String = row.try_get("agent_ids").map_err(db_err)?;
    let schedule_kind: String = row.try_get("schedule_kind").map_err(db_err)?;
    let execution_mode: String = row.try_get("execution_mode").map_err(db_err)?;

    Ok(Job {
        id: parse_uuid(&row.try_get::<String, _>("id").map_err(db_err)?)?,
        name: row.try_get("name").map_err(db_err)?,
        description: row.try_get("description").map_err(db_err)?,
        command: row.try_get("command").map_err(db_err)?,
        execution: decode_optional_json(row, "execution")?,
        notification: decode_optional_json(row, "notification")?,
        resident: row.try_get::<i64, _>("resident").map_err(db_err)? != 0,
        resident_stopped: row.try_get::<i64, _>("resident_stopped").map_err(db_err)? != 0,
        retry_policy: decode_optional_json(row, "retry_policy")?,
        script_path: row.try_get("script_path").map_err(db_err)?,
        working_dir,
        agent_ids: serde_json::from_str(&agent_ids).map_err(CsError::internal)?,
        execution_mode: JobExecutionMode::from_str(&execution_mode).map_err(CsError::internal)?,
        schedule_kind: ScheduleKind::from_str(&schedule_kind).map_err(CsError::internal)?,
        schedule_expr: row.try_get("schedule_expr").map_err(db_err)?,
        enabled: row.try_get::<i64, _>("enabled").map_err(db_err)? != 0,
        disable_reason: row
            .try_get::<Option<String>, _>("disable_reason")
            .map_err(db_err)?
            .as_deref()
            .and_then(DisableReason::parse),
        max_concurrency: row.try_get("max_concurrency").map_err(db_err)?,
        timeout_secs: row.try_get("timeout_secs").map_err(db_err)?,
        labels: parse_labels(&row.try_get::<String, _>("labels").map_err(db_err)?)?,
        created_at: parse_ts(&row.try_get::<String, _>("created_at").map_err(db_err)?)?,
        updated_at: parse_ts(&row.try_get::<String, _>("updated_at").map_err(db_err)?)?,
        group_id: row
            .try_get::<Option<String>, _>("group_id")
            .map_err(db_err)?
            .map(|raw| parse_uuid(&raw))
            .transpose()?,
    })
}

fn row_to_job_group(row: &SqliteRow) -> CsResult<JobGroup> {
    Ok(JobGroup {
        id: parse_uuid(&row.try_get::<String, _>("id").map_err(db_err)?)?,
        name: row.try_get("name").map_err(db_err)?,
        sort_order: row.try_get("sort_order").map_err(db_err)?,
        created_at: parse_ts(&row.try_get::<String, _>("created_at").map_err(db_err)?)?,
        updated_at: parse_ts(&row.try_get::<String, _>("updated_at").map_err(db_err)?)?,
    })
}

fn row_to_job_group_view(row: &SqliteRow) -> CsResult<JobGroupView> {
    Ok(JobGroupView {
        group: row_to_job_group(row)?,
        job_count: row.try_get("job_count").map_err(db_err)?,
    })
}

fn encode_optional_json(value: Option<&impl serde::Serialize>) -> CsResult<Option<String>> {
    value
        .map(serde_json::to_string)
        .transpose()
        .map_err(CsError::internal)
}

fn decode_optional_json<T: serde::de::DeserializeOwned>(
    row: &SqliteRow,
    column: &str,
) -> CsResult<Option<T>> {
    let raw: Option<String> = row.try_get(column).map_err(db_err)?;
    raw.as_deref()
        .map(serde_json::from_str)
        .transpose()
        .map_err(CsError::internal)
}

fn row_to_run(row: &SqliteRow) -> CsResult<JobRun> {
    let agent_id: Option<String> = row.try_get("agent_id").map_err(db_err)?;
    let target_agent_id: Option<String> = row.try_get("target_agent_id").map_err(db_err)?;
    let status: String = row.try_get("status").map_err(db_err)?;
    let trigger: String = row.try_get("trigger").map_err(db_err)?;
    let exit_code: Option<i64> = row.try_get("exit_code").map_err(db_err)?;

    Ok(JobRun {
        id: parse_uuid(&row.try_get::<String, _>("id").map_err(db_err)?)?,
        job_id: parse_uuid(&row.try_get::<String, _>("job_id").map_err(db_err)?)?,
        job_name: row.try_get("job_name").map_err(db_err)?,
        script_commit: row.try_get("script_commit").map_err(db_err)?,
        agent_id: agent_id.map(|raw| parse_uuid(&raw)).transpose()?,
        target_agent_id: target_agent_id.map(|raw| parse_uuid(&raw)).transpose()?,
        status: RunStatus::from_str(&status).map_err(CsError::internal)?,
        trigger: TriggerKind::from_str(&trigger).map_err(CsError::internal)?,
        attempt: row.try_get("attempt").map_err(db_err)?,
        exit_code: exit_code.map(|code| code as i32),
        output: None,
        stderr: None,
        error: None,
        duration_ms: row.try_get("duration_ms").map_err(db_err)?,
        queued_at: parse_ts(&row.try_get::<String, _>("queued_at").map_err(db_err)?)?,
        retry_at: parse_optional_ts(row.try_get("retry_at").map_err(db_err)?)?,
        started_at: parse_optional_ts(row.try_get("started_at").map_err(db_err)?)?,
        finished_at: parse_optional_ts(row.try_get("finished_at").map_err(db_err)?)?,
        lease_expires_at: parse_optional_ts(row.try_get("lease_expires_at").map_err(db_err)?)?,
    })
}

fn row_to_agent(row: &SqliteRow) -> CsResult<Agent> {
    let status: String = row.try_get("status").map_err(db_err)?;
    Ok(Agent {
        id: parse_uuid(&row.try_get::<String, _>("id").map_err(db_err)?)?,
        name: row.try_get("name").map_err(db_err)?,
        hostname: row.try_get("hostname").map_err(db_err)?,
        os: row.try_get("os").map_err(db_err)?,
        arch: row.try_get("arch").map_err(db_err)?,
        version: row.try_get("version").map_err(db_err)?,
        protocol_version: row
            .try_get::<i64, _>("protocol_version")
            .map(|value| value.max(0) as u32)
            .map_err(db_err)?,
        labels: parse_labels(&row.try_get::<String, _>("labels").map_err(db_err)?)?,
        label: row.try_get("label").map_err(db_err)?,
        capacity: row.try_get("capacity").map_err(db_err)?,
        status: AgentStatus::from_str(&status).map_err(CsError::internal)?,
        accepts_tasks: row.try_get("accepts_tasks").map_err(db_err)?,
        last_heartbeat_at: parse_ts(
            &row.try_get::<String, _>("last_heartbeat_at")
                .map_err(db_err)?,
        )?,
        online_since: parse_ts(&row.try_get::<String, _>("online_since").map_err(db_err)?)?,
        registered_at: parse_ts(&row.try_get::<String, _>("registered_at").map_err(db_err)?)?,
    })
}

/// Bring the `agents` table up to date on databases that still have it.
///
/// Only the control-plane database keeps `agents`; workspace databases drop it
/// during the one-time identity migration, so any change to this table would
/// break `sqlx` migrations for workspaces. The column is added idempotently
/// here instead of from the shared migration set.
async fn ensure_agent_columns(pool: &SqlitePool) -> CsResult<()> {
    let present: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM sqlite_schema WHERE type = 'table' AND name = 'agents')",
    )
    .fetch_one(pool)
    .await
    .map_err(db_err)?;
    if !present {
        return Ok(());
    }
    let has_column: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM pragma_table_info('agents') WHERE name = 'protocol_version')",
    )
    .fetch_one(pool)
    .await
    .map_err(db_err)?;
    if !has_column {
        sqlx::query("ALTER TABLE agents ADD COLUMN protocol_version INTEGER NOT NULL DEFAULT 0")
            .execute(pool)
            .await
            .map_err(db_err)?;
    }
    Ok(())
}

/// Enforce one row per node name on databases that keep `agents`.
///
/// Like [`ensure_agent_columns`] this cannot live in the shared migration set:
/// workspace databases have no `agents` table. Existing databases may still
/// hold several rows for one name (the old `name` + `hostname` identity), so the
/// index is only swapped once [`Store::merge_agents_by_name`] has run; until
/// then the legacy index stays in place.
async fn ensure_agent_identity_index(pool: &SqlitePool) -> CsResult<()> {
    let present: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM sqlite_schema WHERE type = 'table' AND name = 'agents')",
    )
    .fetch_one(pool)
    .await
    .map_err(db_err)?;
    if !present {
        return Ok(());
    }
    let duplicated: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM agents GROUP BY name HAVING COUNT(*) > 1)",
    )
    .fetch_one(pool)
    .await
    .map_err(db_err)?;
    if duplicated {
        return Ok(());
    }
    sqlx::query("DROP INDEX IF EXISTS idx_agents_identity")
        .execute(pool)
        .await
        .map_err(db_err)?;
    sqlx::query("CREATE UNIQUE INDEX IF NOT EXISTS idx_agents_name ON agents (name)")
        .execute(pool)
        .await
        .map_err(db_err)?;
    Ok(())
}

fn to_ts(value: DateTime<Utc>) -> String {
    value.to_rfc3339_opts(SecondsFormat::Millis, true)
}

fn parse_ts(raw: &str) -> CsResult<DateTime<Utc>> {
    DateTime::parse_from_rfc3339(raw)
        .map(|value| value.with_timezone(&Utc))
        .map_err(|err| CsError::internal(format!("invalid timestamp `{raw}` in database: {err}")))
}

fn parse_optional_ts(raw: Option<String>) -> CsResult<Option<DateTime<Utc>>> {
    raw.map(|value| parse_ts(&value)).transpose()
}

fn agent_release_status(reports: bool, ready: bool, failed: bool) -> AgentReleaseStatus {
    if !reports {
        AgentReleaseStatus::Unsupported
    } else if ready {
        AgentReleaseStatus::Ready
    } else if failed {
        AgentReleaseStatus::Failed
    } else {
        AgentReleaseStatus::NotReady
    }
}

fn parse_uuid(raw: &str) -> CsResult<Uuid> {
    Uuid::parse_str(raw)
        .map_err(|err| CsError::internal(format!("invalid uuid `{raw}` in database: {err}")))
}

fn parse_labels(raw: &str) -> CsResult<Labels> {
    if raw.trim().is_empty() {
        return Ok(BTreeMap::new());
    }
    serde_json::from_str(raw)
        .map_err(|err| CsError::internal(format!("invalid labels json in database: {err}")))
}

fn labels_to_json(labels: &Labels) -> CsResult<String> {
    serde_json::to_string(labels)
        .map_err(|err| CsError::internal(format!("failed to serialise labels: {err}")))
}

fn db_err(err: sqlx::Error) -> CsError {
    match err {
        sqlx::Error::RowNotFound => CsError::not_found("record not found"),
        other => CsError::internal(format!("database error: {other}")),
    }
}

/// Map a unique-index violation to a user-facing conflict.
fn unique_conflict(err: sqlx::Error) -> CsError {
    let message = err.to_string();
    // Only the name index is a user-visible conflict; a primary-key clash means
    // something else went wrong and should keep its database error.
    // The index covers (workspace_id, name), so SQLite reports both columns.
    if message.contains("UNIQUE constraint failed: job_groups.") {
        CsError::conflict("同名分组已存在")
    } else {
        db_err(err)
    }
}

/// Create the parent directory of a SQLite database file if needed.
fn ensure_parent_dir(database_url: &str) -> CsResult<()> {
    let path = database_url
        .strip_prefix("sqlite://")
        .or_else(|| database_url.strip_prefix("sqlite:"))
        .unwrap_or(database_url);
    let path = path.split('?').next().unwrap_or(path);
    if path.is_empty() || path == ":memory:" {
        return Ok(());
    }

    if let Some(parent) = Path::new(path).parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent).map_err(|err| {
                CsError::internal(crate::fs_hint::message(
                    parent,
                    "create the database directory",
                    &err,
                ))
            })?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::takes_over_live_name;
    use super::Store;

    #[tokio::test]
    async fn server_node_counts_tolerate_a_handle_without_workspace_scope() {
        // A fresh installation starts the console on a workspace-less handle, and
        // the settings page asks for these counters before any workspace exists.
        let store = Store::connect("sqlite::memory:").await.unwrap();
        let counts = store.server_node_counts().await.unwrap();
        assert_eq!(counts.total_agents, 0);
        assert_eq!(counts.online_agents, 0);
        assert_eq!(counts.running_runs, 0);
        assert_eq!(counts.queued_runs, 0);
    }

    #[test]
    fn a_name_held_online_by_another_host_is_reported() {
        // The same `CS_AGENT_NAME` started twice: two processes, one node.
        assert!(takes_over_live_name("online", "3f2a9c1b", "6b0d7e24"));
    }

    #[test]
    fn a_recreated_container_is_not_reported() {
        // A restart or recreate reuses the name from the same hostname, and the
        // old row is still online for a moment either way.
        assert!(!takes_over_live_name("online", "3f2a9c1b", "3f2a9c1b"));
        // The previous node already went offline: nothing is shared.
        assert!(!takes_over_live_name("offline", "3f2a9c1b", "6b0d7e24"));
    }
}
