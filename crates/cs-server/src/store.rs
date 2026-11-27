use std::collections::BTreeMap;
use std::path::Path;
use std::str::FromStr;
use std::time::Duration;

use chrono::{DateTime, SecondsFormat, Utc};
use cs_core::api::{
    AgentHeartbeatPolicy, AgentLocalScriptRelease, AgentOverview, AgentRegisterRequest,
    AgentReleaseStatus, AgentScriptRelease, DashboardSummary, ExecutionRuntime, LogCapturePolicy,
    Page, RetentionPolicy, RuntimeSettings, ScriptChange, ScriptChangeKind, TaskAssignment,
    TaskResultRequest, DEFAULT_RETENTION_POLICY, MAX_TASK_TIMEOUT_SECS,
};
use cs_core::model::{
    Agent, AgentStatus, Job, JobExecutionMode, JobRun, Labels, RunStatus, ScheduleKind,
    TriggerKind, Workflow, WorkflowRun, WorkflowRunStatus, WorkflowRunStep,
};
use cs_core::release::{GitVersion, Publication, ReleaseManifest, ReleasedScript};
use cs_core::{CsError, CsResult};
use sqlx::sqlite::{SqliteConnectOptions, SqliteJournalMode, SqlitePoolOptions, SqliteRow};
use sqlx::{QueryBuilder, Row, Sqlite, SqlitePool};
use uuid::Uuid;

use crate::run_logs::{EncodedLog, RunLogs};

const JOB_COLUMNS: &str = "id, name, description, command, working_dir, agent_ids, schedule_kind, \
     schedule_expr, enabled, max_concurrency, timeout_secs, labels, created_at, updated_at, script_path, execution_mode, execution, notification, resident, resident_stopped";

const AGENT_ACCEPTS_TASKS: &str =
    "EXISTS (SELECT 1 FROM agents WHERE id = ? AND accepts_tasks = 1)";
const RESULT_GRACE_SECS: i64 = 60;

const RUN_COLUMNS: &str =
    "r.id, r.job_id, j.name AS job_name, r.agent_id, r.target_agent_id, r.status, r.trigger, \
     r.attempt, r.exit_code, r.duration_ms, r.queued_at, r.started_at, \
     r.finished_at, r.lease_expires_at, r.script_commit";

const AGENT_COLUMNS: &str =
    "id, name, hostname, os, arch, version, labels, label, capacity, status, accepts_tasks, \
     last_heartbeat_at, registered_at";

/// Filters accepted by [`Store::list_runs`].
#[derive(Debug, Clone)]
pub struct RunFilter {
    pub job_id: Option<Uuid>,
    pub agent_id: Option<Uuid>,
    pub status: Option<RunStatus>,
    pub limit: i64,
    pub offset: i64,
}

/// SQLite-backed persistence layer.
///
/// All access goes through a connection pool and the schema is managed by
/// embedded migrations, so a fresh checkout only needs `cargo run`.
#[derive(Clone)]
pub struct Store {
    pub(crate) pool: SqlitePool,
    script_scope: Option<String>,
    run_logs: RunLogs,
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
             updated_at = ? WHERE id = 1 RETURNING id",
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
        .bind(&timestamp)
        .fetch_one(&self.pool)
        .await
        .map_err(db_err)?;
        settings.updated_at = Some(parse_ts(&timestamp)?);
        Ok(settings)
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
        let options = options
            .create_if_missing(true)
            .journal_mode(SqliteJournalMode::Wal)
            .busy_timeout(Duration::from_secs(5))
            .foreign_keys(true);

        let pool = SqlitePoolOptions::new()
            .max_connections(8)
            .connect_with(options)
            .await
            .map_err(db_err)?;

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
            run_logs,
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

    pub async fn bind_workspaces(
        &self,
        roots: &BTreeMap<String, String>,
    ) -> anyhow::Result<String> {
        let mut tx = self.pool.begin_with("BEGIN IMMEDIATE").await?;
        let stored: Option<String> =
            sqlx::query_scalar("SELECT id FROM workspace_bindings WHERE is_default = 1")
                .fetch_optional(&mut *tx)
                .await?;
        let default_id = stored.unwrap_or_else(|| {
            if roots.contains_key("default") {
                "default".into()
            } else {
                roots.keys().next().expect("at least one workspace").clone()
            }
        });
        anyhow::ensure!(
            roots.contains_key(&default_id),
            "default workspace `{default_id}` must remain configured"
        );
        for (id, root) in roots {
            let registered: Option<String> =
                sqlx::query_scalar("SELECT script_root FROM workspace_bindings WHERE id = ?")
                    .bind(id)
                    .fetch_optional(&mut *tx)
                    .await?;
            if let Some(registered) = registered {
                anyhow::ensure!(
                    &registered == root,
                    "workspace `{id}` is already bound to `{registered}`, not `{root}`"
                );
            } else {
                let owner: Option<String> =
                    sqlx::query_scalar("SELECT id FROM workspace_bindings WHERE script_root = ?")
                        .bind(root)
                        .fetch_optional(&mut *tx)
                        .await?;
                anyhow::ensure!(
                    owner.is_none(),
                    "script directory `{root}` is already bound to workspace `{}`",
                    owner.unwrap_or_default()
                );
                sqlx::query(
                    "INSERT INTO workspace_bindings (id, script_root, is_default) VALUES (?, ?, ?)",
                )
                .bind(id)
                .bind(root)
                .bind(id == &default_id)
                .execute(&mut *tx)
                .await?;
            }
        }
        tx.commit().await?;
        Ok(default_id)
    }

    pub fn with_script_scope(mut self, scope: String) -> Self {
        self.script_scope = Some(scope);
        self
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
            WHERE NOT EXISTS (SELECT 1 FROM workflow_steps ws WHERE ws.job_id = j.id)
              AND (? IS NULL OR enabled = ?) AND (? IS NULL OR ({eligibility}))
            ORDER BY created_at DESC"
        );
        let agent_id = agent.map(|agent| agent.id.to_string());
        let rows = sqlx::query(&sql)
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
             WHERE enabled = 1 AND (resident = 1 OR schedule_kind IN ('cron', 'interval'))
               AND NOT EXISTS (SELECT 1 FROM workflow_steps ws WHERE ws.job_id = jobs.id)
             ORDER BY created_at ASC"
        );
        let rows = sqlx::query(&sql)
            .fetch_all(&self.pool)
            .await
            .map_err(db_err)?;
        rows.iter().map(row_to_job).collect()
    }

    pub async fn get_job(&self, id: Uuid) -> CsResult<Job> {
        let sql = format!("SELECT {JOB_COLUMNS} FROM jobs WHERE id = ?");
        let row = sqlx::query(&sql)
            .bind(id.to_string())
            .fetch_optional(&self.pool)
            .await
            .map_err(db_err)?
            .ok_or_else(|| CsError::not_found(format!("job `{id}` not found")))?;
        row_to_job(&row)
    }

    pub async fn insert_job(&self, job: &Job) -> CsResult<()> {
        let sql = "INSERT INTO jobs (id, name, description, command, working_dir, agent_ids, \
                    schedule_kind, schedule_expr, enabled, max_concurrency, timeout_secs, labels, \
                    created_at, updated_at, script_path, execution_mode, execution, notification, resident, resident_stopped) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)";
        sqlx::query(sql)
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
            .execute(&self.pool)
            .await
            .map_err(db_err)?;
        Ok(())
    }

    pub async fn save_job(&self, job: &Job) -> CsResult<()> {
        let sql = "UPDATE jobs SET name = ?, description = ?, command = ?, working_dir = ?, \
                   agent_ids = ?, schedule_kind = ?, schedule_expr = ?, enabled = ?, \
                     max_concurrency = ?, timeout_secs = ?, labels = ?, updated_at = ?, script_path = ?, execution_mode = ?, execution = ?, notification = ?, resident = ?, resident_stopped = ? WHERE id = ?";
        let result = sqlx::query(sql)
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
            .bind(to_ts(job.updated_at))
            .bind(&job.script_path)
            .bind(job.execution_mode.as_str())
            .bind(encode_optional_json(job.execution.as_ref())?)
            .bind(encode_optional_json(job.notification.as_ref())?)
            .bind(i64::from(job.resident))
            .bind(i64::from(job.resident_stopped))
            .bind(job.id.to_string())
            .execute(&self.pool)
            .await
            .map_err(db_err)?;

        if result.rows_affected() == 0 {
            return Err(CsError::not_found(format!("job `{}` not found", job.id)));
        }
        Ok(())
    }

    pub async fn list_workflows(&self) -> CsResult<Vec<Workflow>> {
        let rows = sqlx::query("SELECT * FROM workflows ORDER BY created_at DESC")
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
        let row = sqlx::query("SELECT * FROM workflows WHERE id = ?")
            .bind(id.to_string())
            .fetch_optional(&self.pool)
            .await
            .map_err(db_err)?
            .ok_or_else(|| CsError::not_found(format!("workflow `{id}` not found")))?;
        self.row_to_workflow(&row).await
    }

    async fn row_to_workflow(&self, row: &SqliteRow) -> CsResult<Workflow> {
        let id = parse_uuid(&row.try_get::<String, _>("id").map_err(db_err)?)?;
        let steps = sqlx::query(
            "SELECT ws.job_id, j.name FROM workflow_steps ws JOIN jobs j ON j.id = ws.job_id WHERE ws.workflow_id = ? ORDER BY ws.position",
        )
        .bind(id.to_string())
        .fetch_all(&self.pool)
        .await
        .map_err(db_err)?;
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
            step_job_ids: steps
                .iter()
                .map(|step| parse_uuid(&step.try_get::<String, _>("job_id").map_err(db_err)?))
                .collect::<CsResult<Vec<_>>>()?,
            step_job_names: steps
                .iter()
                .map(|step| step.try_get("name").map_err(db_err))
                .collect::<CsResult<Vec<_>>>()?,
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
        let exists: bool =
            sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM workflows WHERE id = ?)")
                .bind(workflow.id.to_string())
                .fetch_one(&mut *tx)
                .await
                .map_err(db_err)?;
        if exists {
            let active: bool = sqlx::query_scalar(
                "SELECT EXISTS(SELECT 1 FROM workflow_runs WHERE workflow_id = ? AND status IN ('queued', 'running'))",
            )
            .bind(workflow.id.to_string())
            .fetch_one(&mut *tx)
            .await
            .map_err(db_err)?;
            if active {
                return Err(CsError::conflict("工作流运行期间不能修改步骤或调度配置"));
            }
            sqlx::query(
                "UPDATE workflows SET name = ?, description = ?, schedule_kind = ?, schedule_expr = ?, enabled = ?, updated_at = ? WHERE id = ?",
            )
            .bind(&workflow.name)
            .bind(&workflow.description)
            .bind(workflow.schedule_kind.as_str())
            .bind(&workflow.schedule_expr)
            .bind(i64::from(workflow.enabled))
            .bind(to_ts(workflow.updated_at))
            .bind(workflow.id.to_string())
            .execute(&mut *tx)
            .await
            .map_err(db_err)?;
            sqlx::query("DELETE FROM workflow_steps WHERE workflow_id = ?")
                .bind(workflow.id.to_string())
                .execute(&mut *tx)
                .await
                .map_err(db_err)?;
        } else {
            sqlx::query(
                "INSERT INTO workflows (id, name, description, schedule_kind, schedule_expr, enabled, created_at, updated_at) VALUES (?, ?, ?, ?, ?, ?, ?, ?)",
            )
            .bind(workflow.id.to_string())
            .bind(&workflow.name)
            .bind(&workflow.description)
            .bind(workflow.schedule_kind.as_str())
            .bind(&workflow.schedule_expr)
            .bind(i64::from(workflow.enabled))
            .bind(to_ts(workflow.created_at))
            .bind(to_ts(workflow.updated_at))
            .execute(&mut *tx)
            .await
            .map_err(db_err)?;
        }

        for (position, job_id) in workflow.step_job_ids.iter().enumerate() {
            let job = sqlx::query(
                "SELECT resident, execution_mode FROM jobs WHERE id = ? AND NOT EXISTS (SELECT 1 FROM workflow_steps WHERE job_id = ?)",
            )
            .bind(job_id.to_string())
            .bind(job_id.to_string())
            .fetch_optional(&mut *tx)
            .await
            .map_err(db_err)?
            .ok_or_else(|| CsError::validation(format!("任务 `{job_id}` 不存在或已加入其他工作流")))?;
            let resident: i64 = job.try_get("resident").map_err(db_err)?;
            let execution_mode = JobExecutionMode::from_str(
                &job.try_get::<String, _>("execution_mode").map_err(db_err)?,
            )
            .map_err(CsError::internal)?;
            if resident != 0 || execution_mode == JobExecutionMode::All {
                return Err(CsError::validation(
                    "工作流步骤不能是常驻任务或全部节点执行任务",
                ));
            }
            sqlx::query("INSERT INTO workflow_steps (id, workflow_id, job_id, position) VALUES (?, ?, ?, ?)")
                .bind(Uuid::new_v4().to_string())
                .bind(workflow.id.to_string())
                .bind(job_id.to_string())
                .bind(position as i64)
                .execute(&mut *tx)
                .await
                .map_err(db_err)?;
        }
        tx.commit().await.map_err(db_err)
    }

    pub async fn is_workflow_job(&self, id: Uuid) -> CsResult<bool> {
        sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM workflow_steps WHERE job_id = ?)")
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
            "SELECT EXISTS(SELECT 1 FROM workflow_runs WHERE workflow_id = ? AND status IN ('queued', 'running'))",
        )
        .bind(id.to_string())
        .fetch_one(&mut *tx)
        .await
        .map_err(db_err)?;
        if active {
            return Err(CsError::conflict("工作流运行期间不能删除"));
        }
        let result = sqlx::query("DELETE FROM workflows WHERE id = ?")
            .bind(id.to_string())
            .execute(&mut *tx)
            .await
            .map_err(db_err)?;
        if result.rows_affected() == 0 {
            return Err(CsError::not_found(format!("workflow `{id}` not found")));
        }
        tx.commit().await.map_err(db_err)
    }

    pub async fn list_schedulable_workflows(&self) -> CsResult<Vec<Workflow>> {
        let rows = sqlx::query(
            "SELECT * FROM workflows WHERE enabled = 1 AND schedule_kind IN ('cron', 'interval') ORDER BY created_at",
        )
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
        if workflow.step_job_ids.is_empty() {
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
            "INSERT INTO workflow_runs (id, workflow_id, workflow_name, status, trigger, queued_at) VALUES (?, ?, ?, 'queued', ?, ?)",
        )
        .bind(run_id.to_string())
        .bind(workflow.id.to_string())
        .bind(&workflow.name)
        .bind(trigger.as_str())
        .bind(now)
        .execute(&mut *tx)
        .await
        .map_err(db_err)?;
        for (position, job_id) in workflow.step_job_ids.iter().enumerate() {
            let job_name: String = sqlx::query_scalar("SELECT name FROM jobs WHERE id = ?")
                .bind(job_id.to_string())
                .fetch_optional(&mut *tx)
                .await
                .map_err(db_err)?
                .ok_or_else(|| CsError::validation(format!("任务 `{job_id}` 已不存在")))?;
            sqlx::query(
                "INSERT INTO workflow_run_steps (id, workflow_run_id, job_id, job_name, position, status) VALUES (?, ?, ?, ?, ?, 'waiting')",
            )
            .bind(Uuid::new_v4().to_string())
            .bind(run_id.to_string())
            .bind(job_id.to_string())
            .bind(job_name)
            .bind(position as i64)
            .execute(&mut *tx)
            .await
            .map_err(db_err)?;
        }
        tx.commit().await.map_err(db_err)?;
        Ok(run_id)
    }

    pub async fn advance_workflow_runs(&self) -> CsResult<()> {
        sqlx::query(
            "UPDATE workflow_run_steps SET
                 status = (SELECT CASE WHEN status = 'succeeded' THEN 'succeeded' ELSE 'failed' END FROM job_runs WHERE id = job_run_id),
                 finished_at = COALESCE((SELECT finished_at FROM job_runs WHERE id = job_run_id), ?)
             WHERE status IN ('queued', 'running') AND job_run_id IN (
                 SELECT id FROM job_runs WHERE status IN ('succeeded', 'failed', 'timeout', 'canceled')
             )",
        )
        .bind(to_ts(Utc::now()))
        .execute(&self.pool)
        .await
        .map_err(db_err)?;
        sqlx::query(
            "UPDATE workflow_run_steps SET status = 'skipped', finished_at = ?
             WHERE status = 'waiting' AND workflow_run_id IN (
                 SELECT id FROM workflow_runs WHERE status IN ('queued', 'running')
             ) AND EXISTS (
                 SELECT 1 FROM workflow_run_steps failed
                 WHERE failed.workflow_run_id = workflow_run_steps.workflow_run_id
                   AND failed.status IN ('failed', 'skipped')
             )",
        )
        .bind(to_ts(Utc::now()))
        .execute(&self.pool)
        .await
        .map_err(db_err)?;
        sqlx::query(
            "UPDATE workflow_runs SET status = 'failed', finished_at = ? WHERE status IN ('queued', 'running')
             AND EXISTS (SELECT 1 FROM workflow_run_steps s WHERE s.workflow_run_id = workflow_runs.id AND s.status = 'failed')",
        )
        .bind(to_ts(Utc::now()))
        .execute(&self.pool)
        .await
        .map_err(db_err)?;
        sqlx::query(
            "UPDATE workflow_runs SET status = 'succeeded', finished_at = ? WHERE status IN ('queued', 'running')
             AND NOT EXISTS (SELECT 1 FROM workflow_run_steps s WHERE s.workflow_run_id = workflow_runs.id AND s.status NOT IN ('succeeded'))",
        )
        .bind(to_ts(Utc::now()))
        .execute(&self.pool)
        .await
        .map_err(db_err)?;

        let ready: Vec<String> = sqlx::query_scalar(
            "SELECT current.id FROM workflow_run_steps current
             JOIN workflow_runs r ON r.id = current.workflow_run_id
             WHERE current.status = 'waiting' AND r.status IN ('queued', 'running')
               AND NOT EXISTS (
                 SELECT 1 FROM workflow_run_steps previous
                 WHERE previous.workflow_run_id = current.workflow_run_id
                   AND previous.position < current.position AND previous.status != 'succeeded'
               )
             ORDER BY r.queued_at, current.position LIMIT 100",
        )
        .fetch_all(&self.pool)
        .await
        .map_err(db_err)?;
        for step_id in ready {
            let parsed = parse_uuid(&step_id)?;
            if let Err(err) = self
                .create_runs_inner(
                    self.workflow_step_job_id(parsed).await?,
                    TriggerKind::Schedule,
                    Some(parsed),
                )
                .await
            {
                tracing::warn!(step = %parsed, error = %err, "workflow step could not be queued yet");
            }
        }
        Ok(())
    }

    async fn workflow_step_job_id(&self, step_id: Uuid) -> CsResult<Uuid> {
        let job_id: String =
            sqlx::query_scalar("SELECT job_id FROM workflow_run_steps WHERE id = ?")
                .bind(step_id.to_string())
                .fetch_one(&self.pool)
                .await
                .map_err(db_err)?;
        parse_uuid(&job_id)
    }

    pub async fn list_workflow_runs(
        &self,
        workflow_id: Option<Uuid>,
        limit: i64,
        offset: i64,
    ) -> CsResult<(Vec<WorkflowRun>, i64)> {
        let total: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM workflow_runs WHERE (? IS NULL OR workflow_id = ?)",
        )
        .bind(workflow_id.map(|id| id.to_string()))
        .bind(workflow_id.map(|id| id.to_string()))
        .fetch_one(&self.pool)
        .await
        .map_err(db_err)?;
        let rows = sqlx::query(
            "SELECT * FROM workflow_runs WHERE (? IS NULL OR workflow_id = ?) ORDER BY queued_at DESC LIMIT ? OFFSET ?",
        )
        .bind(workflow_id.map(|id| id.to_string()))
        .bind(workflow_id.map(|id| id.to_string()))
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
        let row = sqlx::query("SELECT * FROM workflow_runs WHERE id = ?")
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
            steps.push(WorkflowRunStep {
                job_id: parse_uuid(&step.try_get::<String, _>("job_id").map_err(db_err)?)?,
                job_name: step.try_get("job_name").map_err(db_err)?,
                position: step.try_get("position").map_err(db_err)?,
                status: step.try_get("status").map_err(db_err)?,
                job_run,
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

    pub async fn delete_job(&self, id: Uuid) -> CsResult<()> {
        let in_workflow: bool =
            sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM workflow_steps WHERE job_id = ?)")
                .bind(id.to_string())
                .fetch_one(&self.pool)
                .await
                .map_err(db_err)?;
        if in_workflow {
            return Err(CsError::conflict(
                "任务属于工作流，请先从工作流中移除后再删除",
            ));
        }
        let result = sqlx::query("DELETE FROM jobs WHERE id = ?")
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
                    SELECT id FROM job_runs WHERE finished_at < ?
                    AND status IN ('succeeded', 'failed', 'timeout', 'canceled')
                    ORDER BY finished_at LIMIT 500
                 ) RETURNING id, job_id, log_hash",
            )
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
    pub async fn create_runs(&self, job_id: Uuid, trigger: TriggerKind) -> CsResult<Vec<Uuid>> {
        self.create_runs_inner(job_id, trigger, None).await
    }

    async fn create_runs_inner(
        &self,
        job_id: Uuid,
        trigger: TriggerKind,
        workflow_step_run_id: Option<Uuid>,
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
                 WHERE current.id = ? AND current.status = 'waiting' AND r.status IN ('queued', 'running')
                   AND NOT EXISTS (SELECT 1 FROM workflow_run_steps previous
                       WHERE previous.workflow_run_id = current.workflow_run_id
                         AND previous.position < current.position AND previous.status != 'succeeded'))",
            )
            .bind(step_id.to_string())
            .fetch_one(&mut *tx)
            .await
            .map_err(db_err)?;
            if !ready {
                return Ok(Vec::new());
            }
        }
        let (mode, path, commit, enabled, has_capacity): (
            String,
            Option<String>,
            Option<String>,
            bool,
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
                    j.enabled = 1,
                    (SELECT COUNT(DISTINCT COALESCE(r.trigger_id, r.id)) FROM job_runs r
                     WHERE r.job_id = j.id AND r.status IN ('queued', 'running')) < j.max_concurrency
                 FROM jobs j LEFT JOIN active ON 1 = 1 WHERE j.id = ?",
            )
            .bind(&self.script_scope)
            .bind(&job_id)
            .fetch_optional(&mut *tx)
            .await
            .map_err(db_err)?
             .ok_or_else(|| CsError::not_found(format!("job `{job_id}` not found")))?;

        if let Some(step_id) = workflow_step_run_id.filter(|_| !enabled) {
            let finished_at = to_ts(Utc::now());
            let workflow_run_id: String =
                sqlx::query_scalar("SELECT workflow_run_id FROM workflow_run_steps WHERE id = ?")
                    .bind(step_id.to_string())
                    .fetch_one(&mut *tx)
                    .await
                    .map_err(db_err)?;
            sqlx::query(
                "UPDATE workflow_run_steps SET status = 'failed', finished_at = ? WHERE id = ?",
            )
            .bind(&finished_at)
            .bind(step_id.to_string())
            .execute(&mut *tx)
            .await
            .map_err(db_err)?;
            sqlx::query("UPDATE workflow_runs SET status = 'failed', finished_at = ? WHERE id = ?")
                .bind(&finished_at)
                .bind(&workflow_run_id)
                .execute(&mut *tx)
                .await
                .map_err(db_err)?;
            sqlx::query(
                "UPDATE workflow_run_steps SET status = 'skipped', finished_at = ? WHERE workflow_run_id = ? AND status = 'waiting'",
            )
            .bind(&finished_at)
            .bind(&workflow_run_id)
            .execute(&mut *tx)
            .await
            .map_err(db_err)?;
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
        if workflow_step_run_id.is_some() && mode == JobExecutionMode::All {
            return Err(CsError::validation("工作流步骤不能配置为全部节点执行"));
        }
        let targets = match mode {
            JobExecutionMode::FirstAvailable => vec![None],
            JobExecutionMode::RandomOne | JobExecutionMode::All => {
                let eligibility = job_eligibility("a.id", "a.labels");
                let mut sql = format!(
                    "SELECT a.id FROM agents a JOIN jobs j ON j.id = ?
                    WHERE {eligibility}"
                );
                if mode == JobExecutionMode::RandomOne {
                    sql.push_str(" AND a.status = 'online' AND a.accepts_tasks = 1 ORDER BY random() LIMIT 1");
                }
                let targets: Vec<String> = sqlx::query_scalar(&sql)
                    .bind(&job_id)
                    .fetch_all(&mut *tx)
                    .await
                    .map_err(db_err)?;
                if targets.is_empty() {
                    return Err(CsError::conflict(match mode {
                        JobExecutionMode::RandomOne => "没有匹配且在线、接收任务的节点",
                        _ => "没有匹配的执行节点",
                    }));
                }
                targets.into_iter().map(Some).collect()
            }
        };

        let trigger_id = Uuid::new_v4().to_string();
        let queued_at = to_ts(Utc::now());
        let mut run_ids = Vec::with_capacity(targets.len());
        for target in targets {
            let run_id = Uuid::new_v4();
            sqlx::query("INSERT INTO job_runs
                (id, job_id, status, trigger, queued_at, script_path, script_commit, target_agent_id, trigger_id, workflow_step_run_id)
                VALUES (?, ?, 'queued', ?, ?, ?, ?, ?, ?, ?)")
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
                "UPDATE workflow_run_steps SET status = 'queued', job_run_id = ? WHERE id = ? AND status = 'waiting'",
            )
            .bind(run_ids[0].to_string())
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
             LEFT JOIN jobs j ON j.id = r.job_id WHERE r.id = ?"
        );
        let row = sqlx::query(&sql)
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
            run.error = Some("lease expired before the agent reported a result".to_owned());
        }
        Ok(run)
    }

    pub async fn list_runs(&self, filter: &RunFilter) -> CsResult<Page<JobRun>> {
        let mut count_qb = QueryBuilder::<Sqlite>::new(
            "SELECT COUNT(*) FROM job_runs r WHERE r.workflow_step_run_id IS NULL",
        );
        push_run_filters(&mut count_qb, filter);
        let total: i64 = count_qb
            .build_query_scalar()
            .fetch_one(&self.pool)
            .await
            .map_err(db_err)?;

        let mut qb = QueryBuilder::<Sqlite>::new(format!(
            "SELECT {RUN_COLUMNS} FROM job_runs r LEFT JOIN jobs j ON j.id = r.job_id WHERE r.workflow_step_run_id IS NULL"
        ));
        push_run_filters(&mut qb, filter);
        qb.push(" ORDER BY r.queued_at DESC LIMIT ")
            .push_bind(filter.limit)
            .push(" OFFSET ")
            .push_bind(filter.offset);

        let rows = qb.build().fetch_all(&self.pool).await.map_err(db_err)?;
        let items = rows.iter().map(row_to_run).collect::<CsResult<Vec<_>>>()?;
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
        ready_releases: &[String],
        supports_execution_options: bool,
    ) -> CsResult<Vec<TaskAssignment>> {
        let now = Utc::now();
        let agent_id = agent_id.to_string();
        let agent_labels = labels_to_json(agent_labels)?;
        let eligibility = run_eligibility("r");
        let select_sql = format!(
            "SELECT r.id AS run_id, r.job_id, j.name AS job_name, j.command, j.working_dir, \
              j.timeout_secs, j.labels, j.execution, r.script_path, r.script_commit, j.resident
             FROM job_runs r JOIN jobs j ON j.id = r.job_id
             WHERE r.status = 'queued' AND {eligibility}
               AND {AGENT_ACCEPTS_TASKS}
               AND (j.execution IS NULL OR ?)
               AND (r.script_commit IS NULL OR r.script_commit IN (SELECT value FROM json_each(?)))
             ORDER BY r.queued_at ASC
             LIMIT ?",
        );
        let candidates = sqlx::query(&select_sql)
            .bind(&agent_id)
            .bind(&agent_id)
            .bind(&agent_labels)
            .bind(&agent_id)
            .bind(supports_execution_options)
            .bind(serde_json::to_string(ready_releases).map_err(CsError::internal)?)
            .bind(capacity.saturating_mul(8).max(capacity))
            .fetch_all(&self.pool)
            .await
            .map_err(db_err)?;

        let eligibility = run_eligibility("job_runs");
        let claim_sql = format!(
            "UPDATE job_runs SET status = 'running', agent_id = ?, started_at = ?, \
              lease_expires_at = ?, last_reported_at = ? WHERE id = ? AND status = 'queued'
              AND {AGENT_ACCEPTS_TASKS}
              AND EXISTS (
                   SELECT 1 FROM jobs j WHERE j.id = job_runs.job_id AND {eligibility}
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
                .bind(run_id.to_string())
                .bind(&agent_id)
                .bind(&agent_id)
                .bind(&agent_id)
                .bind(&agent_labels)
                .bind(supports_execution_options)
                .execute(&self.pool)
                .await
                .map_err(db_err)?;

            if result.rows_affected() == 1 {
                if let Some(step_run_id) = sqlx::query_scalar::<_, Option<String>>(
                    "SELECT workflow_step_run_id FROM job_runs WHERE id = ?",
                )
                .bind(run_id.to_string())
                .fetch_one(&self.pool)
                .await
                .map_err(db_err)?
                {
                    sqlx::query("UPDATE workflow_run_steps SET status = 'running' WHERE id = ? AND status = 'queued'")
                        .bind(&step_run_id)
                        .execute(&self.pool)
                        .await
                        .map_err(db_err)?;
                    sqlx::query(
                        "UPDATE workflow_runs SET status = 'running', started_at = COALESCE(started_at, ?) WHERE id = (SELECT workflow_run_id FROM workflow_run_steps WHERE id = ?)",
                    )
                    .bind(to_ts(now))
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
            WHERE r.status = 'queued' AND r.script_commit IS NOT NULL AND {eligibility}
            AND r.script_commit NOT IN (SELECT value FROM json_each(?)) ORDER BY r.queued_at LIMIT 1");
        sqlx::query_scalar(&sql)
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
        sqlx::query_scalar("SELECT COUNT(*) FROM workspace_bindings")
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
             WHERE id = ? AND agent_id = ? AND status = 'running' RETURNING job_id",
        )
        .bind(status.as_str())
        .bind(result.exit_code)
        .bind(hash)
        .bind(result.duration_ms)
        .bind(to_ts(Utc::now()))
        .bind(result.run_id.to_string())
        .bind(result.agent_id.to_string())
        .fetch_optional(&mut *tx)
        .await
        .map_err(db_err)?;

        if let Some(job_id) = job_id {
            let finished_at = to_ts(Utc::now());
            if status == RunStatus::Succeeded {
                sqlx::query("UPDATE jobs SET resident_stopped = 1 WHERE id = ? AND resident = 1")
                    .bind(&job_id)
                    .execute(&mut *tx)
                    .await
                    .map_err(db_err)?;
            }
            let workflow_step: Option<(String, String)> = sqlx::query_as(
                "SELECT id, workflow_run_id FROM workflow_run_steps WHERE job_run_id = ?",
            )
            .bind(result.run_id.to_string())
            .fetch_optional(&mut *tx)
            .await
            .map_err(db_err)?;
            if let Some((step_id, workflow_run_id)) = workflow_step {
                let step_status = if status == RunStatus::Succeeded {
                    "succeeded"
                } else {
                    "failed"
                };
                sqlx::query(
                    "UPDATE workflow_run_steps SET status = ?, finished_at = ? WHERE id = ?",
                )
                .bind(step_status)
                .bind(&finished_at)
                .bind(&step_id)
                .execute(&mut *tx)
                .await
                .map_err(db_err)?;
                if status == RunStatus::Succeeded {
                    sqlx::query(
                        "UPDATE workflow_runs SET status = 'succeeded', finished_at = ? WHERE id = ? AND NOT EXISTS (
                            SELECT 1 FROM workflow_run_steps WHERE workflow_run_id = ? AND status != 'succeeded'
                        )",
                    )
                    .bind(&finished_at)
                    .bind(&workflow_run_id)
                    .bind(&workflow_run_id)
                    .execute(&mut *tx)
                    .await
                    .map_err(db_err)?;
                } else {
                    sqlx::query(
                        "UPDATE workflow_runs SET status = 'failed', finished_at = ? WHERE id = ?",
                    )
                    .bind(&finished_at)
                    .bind(&workflow_run_id)
                    .execute(&mut *tx)
                    .await
                    .map_err(db_err)?;
                    sqlx::query(
                        "UPDATE workflow_run_steps SET status = 'skipped', finished_at = ? WHERE workflow_run_id = ? AND status = 'waiting'",
                    )
                    .bind(&finished_at)
                    .bind(&workflow_run_id)
                    .execute(&mut *tx)
                    .await
                    .map_err(db_err)?;
                }
            }
            if let Some(log) = log {
                self.run_logs
                    .write(parse_uuid(&job_id)?, result.run_id, log)
                    .await?;
            }
            tx.commit().await.map_err(db_err)?;
            return Ok(());
        }

        if retry_safe {
            let accepted: bool = sqlx::query_scalar(
                "SELECT EXISTS(SELECT 1 FROM job_runs WHERE id = ? AND agent_id = ? AND status = ? \
                 AND exit_code IS ? AND log_hash IS ? AND lease_expired = 0 AND duration_ms IS ?)",
            )
            .bind(result.run_id.to_string()).bind(result.agent_id.to_string()).bind(status.as_str())
            .bind(result.exit_code).bind(hash).bind(result.duration_ms)
            .fetch_one(&mut *tx).await.map_err(db_err)?;
            if accepted {
                return Ok(());
            }
        }

        let existing: Option<String> =
            sqlx::query_scalar("SELECT status FROM job_runs WHERE id = ?")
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
             WHERE agent_id = ? AND status = 'running'
               AND id IN (SELECT value FROM json_each(?))",
        )
        .bind(to_ts(Utc::now()))
        .bind(to_ts(
            Utc::now() + chrono::Duration::seconds(MAX_TASK_TIMEOUT_SECS),
        ))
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
             LEFT JOIN job_runs r ON r.id = requested.value AND r.agent_id = ? AND r.status = 'running'
             LEFT JOIN jobs j ON j.id = r.job_id
             WHERE r.id IS NULL OR (j.resident = 1 AND j.enabled = 0)",
        )
        .bind(serde_json::to_string(run_ids).map_err(CsError::internal)?)
        .bind(agent_id.to_string())
        .fetch_all(&self.pool)
        .await
        .map_err(db_err)?;
        rows.iter().map(|id| parse_uuid(id)).collect()
    }

    /// Fail runs that missed their deadline or are no longer being reported.
    pub async fn expire_leases(&self, now: DateTime<Utc>, offline_secs: i64) -> CsResult<u64> {
        let cutoff = to_ts(now - chrono::Duration::seconds(offline_secs));
        let result = sqlx::query(
            "UPDATE job_runs SET status = 'failed', lease_expired = 1, finished_at = ?, \
             lease_expires_at = NULL
             WHERE status = 'running' AND (lease_expires_at <= ? OR COALESCE(
                 last_reported_at, (SELECT last_heartbeat_at FROM agents WHERE id = job_runs.agent_id), started_at
             ) <= ?)",
        )
        .bind(to_ts(now))
        .bind(to_ts(now))
        .bind(cutoff)
        .execute(&self.pool)
        .await
        .map_err(db_err)?;
        Ok(result.rows_affected())
    }

    // ── Agents ──────────────────────────────────────────────────────────────

    /// Register an agent. Re-registering the same `name` + `hostname` pair
    /// refreshes the existing row instead of creating duplicates.
    pub async fn register_agent(&self, request: &AgentRegisterRequest) -> CsResult<Uuid> {
        let labels = labels_to_json(&request.labels)?;
        let now = to_ts(Utc::now());

        let existing: Option<String> =
            sqlx::query_scalar("SELECT id FROM agents WHERE name = ? AND hostname = ?")
                .bind(&request.name)
                .bind(&request.hostname)
                .fetch_optional(&self.pool)
                .await
                .map_err(db_err)?;

        if let Some(raw_id) = existing {
            let id = parse_uuid(&raw_id)?;
            sqlx::query(
                "UPDATE agents SET os = ?, arch = ?, version = ?, labels = ?, label = ?, capacity = ?, \
                 status = 'online', last_heartbeat_at = ?, ready_releases = NULL WHERE id = ?",
            )
            .bind(&request.os)
            .bind(&request.arch)
            .bind(&request.version)
            .bind(labels)
            .bind(&request.label)
            .bind(request.capacity.max(1))
            .bind(&now)
            .bind(id.to_string())
            .execute(&self.pool)
            .await
            .map_err(db_err)?;
            return Ok(id);
        }

        let id = Uuid::new_v4();
        sqlx::query(
            "INSERT INTO agents (id, name, hostname, os, arch, version, labels, label, capacity, \
             status, last_heartbeat_at, registered_at) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, 'online', ?, ?)",
        )
        .bind(id.to_string())
        .bind(&request.name)
        .bind(&request.hostname)
        .bind(&request.os)
        .bind(&request.arch)
        .bind(&request.version)
        .bind(labels)
        .bind(&request.label)
        .bind(request.capacity.max(1))
        .bind(&now)
        .bind(&now)
        .execute(&self.pool)
        .await
        .map_err(db_err)?;

        Ok(id)
    }

    pub async fn record_agent_contact(
        &self,
        id: Uuid,
        polled: bool,
        ready: Option<&[String]>,
        failed: Option<&[String]>,
    ) -> CsResult<()> {
        let json = |ids: Option<&[String]>| {
            ids.map(serde_json::to_string)
                .transpose()
                .map_err(CsError::internal)
        };
        let ready_json = json(ready)?;
        let result = sqlx::query(
            "UPDATE agents SET status = 'online', last_heartbeat_at = ?,
             ready_releases = CASE WHEN ? THEN ? ELSE ready_releases END,
             failed_releases = CASE WHEN ? THEN ? ELSE failed_releases END,
             local_release = COALESCE(?, local_release) WHERE id = ?",
        )
        .bind(to_ts(Utc::now()))
        .bind(polled || ready.is_some())
        .bind(&ready_json)
        .bind(failed.is_some())
        .bind(json(failed)?)
        .bind(ready.and_then(|ids| ids.first()))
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

    pub async fn list_agents(&self) -> CsResult<Vec<AgentOverview>> {
        let sql = format!(
            "WITH active AS (SELECT commit_id FROM script_publications WHERE scope = ? ORDER BY id DESC LIMIT 1)
             SELECT {AGENT_COLUMNS}, active.commit_id AS release_id, agents.local_release AS local_id,
                    EXISTS (SELECT 1 FROM json_each(agents.ready_releases) WHERE value = active.commit_id) AS is_ready,
                    EXISTS (SELECT 1 FROM json_each(agents.failed_releases) WHERE value = active.commit_id) AS failed,
                    local.manifest ->> '$.version.summary' AS local_summary,
                    (SELECT COUNT(*) FROM job_runs r WHERE r.agent_id = agents.id AND r.status = 'running') AS running_count,
                    (SELECT published_at FROM script_publications WHERE commit_id = local.commit_id
                       ORDER BY id LIMIT 1) AS local_published_at
             FROM agents LEFT JOIN active ON 1 = 1
             LEFT JOIN script_releases local ON local.commit_id = agents.local_release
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
                let failed: bool = row.try_get("failed").map_err(db_err)?;
                let ready: bool = row.try_get("is_ready").map_err(db_err)?;
                let script_release = version_id.map(|version_id| AgentScriptRelease {
                    version_id,
                    status: if ready {
                        AgentReleaseStatus::Ready
                    } else if failed {
                        AgentReleaseStatus::Failed
                    } else {
                        AgentReleaseStatus::NotReady
                    },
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
                    agent,
                    running_count: row.try_get("running_count").map_err(db_err)?,
                    capacity_override: None,
                    script_release,
                    local_script_release,
                })
            })
            .collect()
    }

    pub async fn agent_capacity_override(
        &self,
        name: &str,
        hostname: &str,
    ) -> CsResult<Option<u32>> {
        sqlx::query_scalar(
            "SELECT capacity FROM agent_capacity_overrides WHERE name = ? AND hostname = ?",
        )
        .bind(name)
        .bind(hostname)
        .fetch_optional(&self.pool)
        .await
        .map_err(db_err)
    }

    pub async fn agent_capacity_overrides(&self) -> CsResult<BTreeMap<(String, String), u32>> {
        let rows: Vec<(String, String, u32)> =
            sqlx::query_as("SELECT name, hostname, capacity FROM agent_capacity_overrides")
                .fetch_all(&self.pool)
                .await
                .map_err(db_err)?;
        Ok(rows
            .into_iter()
            .map(|(name, hostname, capacity)| ((name, hostname), capacity))
            .collect())
    }

    pub async fn set_agent_capacity_override(
        &self,
        agent: &Agent,
        capacity: Option<u32>,
    ) -> CsResult<()> {
        let query = match capacity {
            Some(capacity) => sqlx::query(
                "INSERT INTO agent_capacity_overrides (name, hostname, capacity) VALUES (?, ?, ?)
                 ON CONFLICT (name, hostname) DO UPDATE SET capacity = excluded.capacity",
            )
            .bind(&agent.name)
            .bind(&agent.hostname)
            .bind(capacity),
            None => {
                sqlx::query("DELETE FROM agent_capacity_overrides WHERE name = ? AND hostname = ?")
                    .bind(&agent.name)
                    .bind(&agent.hostname)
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
                EXISTS (SELECT 1 FROM jobs j, json_each(j.agent_ids) candidate WHERE candidate.value = a.id)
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
                "仍有任务绑定此节点，请先修改任务的候选节点",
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

    pub async fn dashboard_summary(&self) -> CsResult<DashboardSummary> {
        let start_of_day = Utc::now()
            .date_naive()
            .and_hms_opt(0, 0, 0)
            .expect("midnight is a valid time")
            .and_utc();
        let today = to_ts(start_of_day);

        let row = sqlx::query(
            "SELECT
               (SELECT COUNT(*) FROM jobs) AS jobs_total,
               (SELECT COUNT(*) FROM jobs WHERE enabled = 1) AS jobs_enabled,
               (SELECT COUNT(*) FROM agents) AS agents_total,
               (SELECT COUNT(*) FROM agents WHERE status = 'online') AS agents_online,
               (SELECT COUNT(*) FROM job_runs WHERE queued_at >= ?) AS runs_today,
               (SELECT COUNT(*) FROM job_runs WHERE queued_at >= ? AND status = 'succeeded')
                 AS runs_succeeded_today,
               (SELECT COUNT(*) FROM job_runs WHERE queued_at >= ? AND status IN ('failed', 'timeout'))
                 AS runs_failed_today,
               (SELECT COUNT(*) FROM job_runs WHERE status = 'queued') AS queued_runs,
               (SELECT COUNT(*) FROM job_runs WHERE status = 'running') AS running_runs",
        )
        .bind(&today)
        .bind(&today)
        .bind(&today)
        .fetch_one(&self.pool)
        .await
        .map_err(db_err)?;

        let jobs_total: i64 = row.try_get("jobs_total").map_err(db_err)?;
        let jobs_enabled: i64 = row.try_get("jobs_enabled").map_err(db_err)?;
        let agents_total: i64 = row.try_get("agents_total").map_err(db_err)?;
        let agents_online: i64 = row.try_get("agents_online").map_err(db_err)?;
        let runs_today: i64 = row.try_get("runs_today").map_err(db_err)?;
        let runs_succeeded_today: i64 = row.try_get("runs_succeeded_today").map_err(db_err)?;
        let runs_failed_today: i64 = row.try_get("runs_failed_today").map_err(db_err)?;
        let queued_runs: i64 = row.try_get("queued_runs").map_err(db_err)?;
        let running_runs: i64 = row.try_get("running_runs").map_err(db_err)?;

        let finished = runs_succeeded_today + runs_failed_today;
        let success_rate = if finished > 0 {
            runs_succeeded_today as f64 / finished as f64 * 100.0
        } else {
            0.0
        };

        Ok(DashboardSummary {
            jobs_total,
            jobs_enabled,
            agents_total,
            agents_online,
            runs_today,
            runs_succeeded_today,
            runs_failed_today,
            queued_runs,
            running_runs,
            success_rate,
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

// Bind target ID, eligible agent ID and agent labels in that order.
fn run_eligibility(run: &str) -> String {
    let eligibility = job_eligibility("?", "?");
    format!("({run}.target_agent_id = ? OR ({run}.target_agent_id IS NULL AND ({eligibility})))")
}

fn push_run_filters(qb: &mut QueryBuilder<'_, Sqlite>, filter: &RunFilter) {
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
        script_path: row.try_get("script_path").map_err(db_err)?,
        working_dir,
        agent_ids: serde_json::from_str(&agent_ids).map_err(CsError::internal)?,
        execution_mode: JobExecutionMode::from_str(&execution_mode).map_err(CsError::internal)?,
        schedule_kind: ScheduleKind::from_str(&schedule_kind).map_err(CsError::internal)?,
        schedule_expr: row.try_get("schedule_expr").map_err(db_err)?,
        enabled: row.try_get::<i64, _>("enabled").map_err(db_err)? != 0,
        max_concurrency: row.try_get("max_concurrency").map_err(db_err)?,
        timeout_secs: row.try_get("timeout_secs").map_err(db_err)?,
        labels: parse_labels(&row.try_get::<String, _>("labels").map_err(db_err)?)?,
        created_at: parse_ts(&row.try_get::<String, _>("created_at").map_err(db_err)?)?,
        updated_at: parse_ts(&row.try_get::<String, _>("updated_at").map_err(db_err)?)?,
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
        labels: parse_labels(&row.try_get::<String, _>("labels").map_err(db_err)?)?,
        label: row.try_get("label").map_err(db_err)?,
        capacity: row.try_get("capacity").map_err(db_err)?,
        status: AgentStatus::from_str(&status).map_err(CsError::internal)?,
        accepts_tasks: row.try_get("accepts_tasks").map_err(db_err)?,
        last_heartbeat_at: parse_ts(
            &row.try_get::<String, _>("last_heartbeat_at")
                .map_err(db_err)?,
        )?,
        registered_at: parse_ts(&row.try_get::<String, _>("registered_at").map_err(db_err)?)?,
    })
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
                CsError::internal(format!(
                    "failed to create database directory `{}`: {err}",
                    parent.display()
                ))
            })?;
        }
    }
    Ok(())
}
