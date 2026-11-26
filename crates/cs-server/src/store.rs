use std::collections::BTreeMap;
use std::path::Path;
use std::str::FromStr;
use std::time::Duration;

use chrono::{DateTime, SecondsFormat, Utc};
use cs_core::api::{
    AgentHeartbeatPolicy, AgentLocalScriptRelease, AgentOverview, AgentRegisterRequest,
    AgentReleaseStatus, AgentScriptRelease, DashboardSummary, LogCapturePolicy, Page,
    RuntimeSettings, ScriptChange, ScriptChangeKind, TaskAssignment, TaskResultRequest,
};
use cs_core::model::{
    Agent, AgentStatus, Job, JobRun, Labels, RunStatus, ScheduleKind, TriggerKind,
};
use cs_core::release::{GitVersion, Publication, ReleaseManifest, ReleasedScript};
use cs_core::{CsError, CsResult};
use sqlx::sqlite::{SqliteConnectOptions, SqliteJournalMode, SqlitePoolOptions, SqliteRow};
use sqlx::{QueryBuilder, Row, Sqlite, SqlitePool};
use uuid::Uuid;

use crate::run_logs::{EncodedLog, RunLogs};

const JOB_COLUMNS: &str = "id, name, description, command, working_dir, agent_ids, schedule_kind, \
     schedule_expr, enabled, max_concurrency, timeout_secs, labels, created_at, updated_at, script_path";

// Bind the polling agent ID and its labels, in that order. Apply before LIMIT
// and recheck when claiming so an intervening job edit cannot bypass routing.
const LEASE_ELIGIBILITY: &str = "(json_array_length(j.agent_ids) = 0 OR EXISTS (
    SELECT 1 FROM json_each(j.agent_ids) AS candidate WHERE candidate.value = ?
)) AND NOT EXISTS (
    SELECT 1 FROM json_each(j.labels) AS required WHERE NOT EXISTS (
        SELECT 1 FROM json_each(?) AS available
        WHERE available.key = required.key AND available.value = required.value
    )
)";
const AGENT_ACCEPTS_TASKS: &str =
    "EXISTS (SELECT 1 FROM agents WHERE id = ? AND accepts_tasks = 1)";

const RUN_COLUMNS: &str = "r.id, r.job_id, j.name AS job_name, r.agent_id, r.status, r.trigger, \
     r.attempt, r.exit_code, r.duration_ms, r.queued_at, r.started_at, \
     r.finished_at, r.lease_expires_at, r.script_commit";

const AGENT_COLUMNS: &str =
    "id, name, hostname, os, arch, version, labels, label, capacity, status, accepts_tasks, \
     last_heartbeat_at, registered_at";

/// Filters accepted by [`Store::list_runs`].
#[derive(Debug, Clone)]
pub struct RunFilter {
    pub job_id: Option<Uuid>,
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
    pub async fn runtime_settings(&self) -> CsResult<RuntimeSettings> {
        let (poll, check, offline, head, tail, limit, updated): (
            i32,
            i32,
            i32,
            u32,
            u32,
            u32,
            Option<String>,
        ) = sqlx::query_as(
            "SELECT poll_interval_secs, check_interval_secs, offline_after_secs, \
                 log_head_lines, log_tail_lines, log_max_stream_kib, updated_at \
                 FROM runtime_settings WHERE id = 1",
        )
        .fetch_one(&self.pool)
        .await
        .map_err(db_err)?;
        Ok(RuntimeSettings {
            agent_heartbeat: AgentHeartbeatPolicy {
                poll_interval_secs: poll as u64,
                check_interval_secs: check as u64,
                offline_after_secs: i64::from(offline),
            },
            log_capture: LogCapturePolicy {
                head_lines: head,
                tail_lines: tail,
                max_stream_kib: limit,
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
             updated_at = ? WHERE id = 1 RETURNING id",
        )
        .bind(policy.poll_interval_secs as i64)
        .bind(policy.check_interval_secs as i64)
        .bind(policy.offline_after_secs)
        .bind(settings.log_capture.head_lines)
        .bind(settings.log_capture.tail_lines)
        .bind(settings.log_capture.max_stream_kib)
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

        sqlx::migrate!("./migrations")
            .run(&pool)
            .await
            .map_err(|err| CsError::internal(format!("failed to run migrations: {err}")))?;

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

    pub async fn list_jobs(&self, enabled: Option<bool>) -> CsResult<Vec<Job>> {
        let mut qb = QueryBuilder::<Sqlite>::new(format!("SELECT {JOB_COLUMNS} FROM jobs"));
        match enabled {
            Some(true) => {
                qb.push(" WHERE enabled = 1");
            }
            Some(false) => {
                qb.push(" WHERE enabled = 0");
            }
            None => {}
        }
        qb.push(" ORDER BY created_at DESC");

        let rows = qb.build().fetch_all(&self.pool).await.map_err(db_err)?;
        rows.iter().map(row_to_job).collect()
    }

    /// Enabled jobs with a time-based schedule, used by the scheduler loop.
    pub async fn list_schedulable_jobs(&self) -> CsResult<Vec<Job>> {
        let sql = format!(
            "SELECT {JOB_COLUMNS} FROM jobs \
             WHERE enabled = 1 AND schedule_kind IN ('cron', 'interval') ORDER BY created_at ASC"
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
                   created_at, updated_at, script_path) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)";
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
            .execute(&self.pool)
            .await
            .map_err(db_err)?;
        Ok(())
    }

    pub async fn save_job(&self, job: &Job) -> CsResult<()> {
        let sql = "UPDATE jobs SET name = ?, description = ?, command = ?, working_dir = ?, \
                   agent_ids = ?, schedule_kind = ?, schedule_expr = ?, enabled = ?, \
                   max_concurrency = ?, timeout_secs = ?, labels = ?, updated_at = ?, script_path = ? WHERE id = ?";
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
            .bind(job.id.to_string())
            .execute(&self.pool)
            .await
            .map_err(db_err)?;

        if result.rows_affected() == 0 {
            return Err(CsError::not_found(format!("job `{}` not found", job.id)));
        }
        Ok(())
    }

    pub async fn delete_job(&self, id: Uuid) -> CsResult<()> {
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

    /// Queue a run when the job's concurrency budget allows it.
    ///
    /// The concurrency check happens inside the `INSERT ... SELECT` so two
    /// concurrent trigger requests cannot both overbook a job.
    pub async fn create_run(&self, job_id: Uuid, trigger: TriggerKind) -> CsResult<Option<JobRun>> {
        let run_id = Uuid::new_v4();
        let queued_at = to_ts(Utc::now());

        let result = sqlx::query(
            "WITH active AS (SELECT s.commit_id, s.manifest FROM script_publications p
               JOIN script_releases s ON s.commit_id = p.commit_id WHERE p.scope = ?
               ORDER BY p.id DESC LIMIT 1)
             INSERT INTO job_runs (id, job_id, status, trigger, attempt, queued_at, script_path, script_commit)
             SELECT ?, ?, 'queued', ?, 1, ?, j.script_path,
                    CASE WHEN j.script_path IS NOT NULL THEN active.commit_id END
             FROM jobs j LEFT JOIN active ON 1 = 1
             WHERE j.id = ?
               AND (j.script_path IS NULL OR EXISTS (SELECT 1 FROM json_each(active.manifest, '$.files')
                    WHERE value ->> '$.path' = j.script_path AND value ->> '$.executable' = 1))
               AND (SELECT COUNT(*) FROM job_runs r
                    WHERE r.job_id = j.id AND r.status IN ('queued', 'running')) < j.max_concurrency",
        )
        .bind(&self.script_scope)
        .bind(run_id.to_string())
        .bind(job_id.to_string())
        .bind(trigger.as_str())
        .bind(&queued_at)
        .bind(job_id.to_string())
        .execute(&self.pool)
        .await
        .map_err(db_err)?;

        if result.rows_affected() == 0 {
            if let Some(path) = self.get_job(job_id).await?.script_path {
                let active = self.active_release().await?;
                if !active.is_some_and(|m| m.files.iter().any(|f| f.path == path && f.executable)) {
                    return Err(CsError::conflict(format!(
                        "当前发布版本中没有可执行脚本 {path}"
                    )));
                }
            }
            return Ok(None);
        }
        Ok(Some(self.get_run(run_id).await?))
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
        let mut count_qb =
            QueryBuilder::<Sqlite>::new("SELECT COUNT(*) FROM job_runs r WHERE 1 = 1");
        push_run_filters(&mut count_qb, filter);
        let total: i64 = count_qb
            .build_query_scalar()
            .fetch_one(&self.pool)
            .await
            .map_err(db_err)?;

        let mut qb = QueryBuilder::<Sqlite>::new(format!(
            "SELECT {RUN_COLUMNS} FROM job_runs r LEFT JOIN jobs j ON j.id = r.job_id WHERE 1 = 1"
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
        lease_secs: i64,
        ready_releases: &[String],
    ) -> CsResult<Vec<TaskAssignment>> {
        let now = Utc::now();
        let agent_id = agent_id.to_string();
        let agent_labels = labels_to_json(agent_labels)?;
        let select_sql = format!(
            "SELECT r.id AS run_id, r.job_id, j.name AS job_name, j.command, j.working_dir, \
             j.timeout_secs, j.labels, r.script_path, r.script_commit
             FROM job_runs r JOIN jobs j ON j.id = r.job_id
             WHERE r.status = 'queued' AND {LEASE_ELIGIBILITY}
               AND {AGENT_ACCEPTS_TASKS}
               AND (r.script_commit IS NULL OR r.script_commit IN (SELECT value FROM json_each(?)))
             ORDER BY r.queued_at ASC
             LIMIT ?",
        );
        let candidates = sqlx::query(&select_sql)
            .bind(&agent_id)
            .bind(&agent_labels)
            .bind(&agent_id)
            .bind(serde_json::to_string(ready_releases).map_err(CsError::internal)?)
            .bind(capacity.saturating_mul(8).max(capacity))
            .fetch_all(&self.pool)
            .await
            .map_err(db_err)?;

        let claim_sql = format!(
            "UPDATE job_runs SET status = 'running', agent_id = ?, started_at = ?, \
              lease_expires_at = ? WHERE id = ? AND status = 'queued'
              AND {AGENT_ACCEPTS_TASKS}
              AND EXISTS (
                 SELECT 1 FROM jobs j WHERE j.id = job_runs.job_id AND {LEASE_ELIGIBILITY}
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

            let result = sqlx::query(&claim_sql)
                .bind(&agent_id)
                .bind(to_ts(now))
                .bind(to_ts(now + chrono::Duration::seconds(lease_secs)))
                .bind(run_id.to_string())
                .bind(&agent_id)
                .bind(&agent_id)
                .bind(&agent_labels)
                .execute(&self.pool)
                .await
                .map_err(db_err)?;

            if result.rows_affected() == 1 {
                let script_commit: Option<String> = row.try_get("script_commit").map_err(db_err)?;
                tasks.push(TaskAssignment {
                    run_id,
                    job_id,
                    job_name: row.try_get("job_name").map_err(db_err)?,
                    command: row.try_get("command").map_err(db_err)?,
                    working_dir: row.try_get("working_dir").map_err(db_err)?,
                    timeout_secs: row.try_get("timeout_secs").map_err(db_err)?,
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
        let sql = format!("SELECT r.script_commit FROM job_runs r JOIN jobs j ON j.id = r.job_id
            WHERE r.status = 'queued' AND r.script_commit IS NOT NULL AND {LEASE_ELIGIBILITY}
            AND r.script_commit NOT IN (SELECT value FROM json_each(?)) ORDER BY r.queued_at LIMIT 1");
        sqlx::query_scalar(&sql)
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
        sqlx::query(
            "INSERT INTO script_publications (commit_id, published_at, scope) VALUES (?, ?, ?)",
        )
        .bind(commit)
        .bind(to_ts(published_at))
        .bind(&self.script_scope)
        .execute(&mut *transaction)
        .await
        .map_err(db_err)?;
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

    /// Fail runs whose agent stopped reporting before the lease expired.
    pub async fn expire_leases(&self, now: DateTime<Utc>) -> CsResult<u64> {
        let result = sqlx::query(
            "UPDATE job_runs SET status = 'failed', lease_expired = 1, finished_at = ?, \
             lease_expires_at = NULL
             WHERE status = 'running' AND lease_expires_at IS NOT NULL AND lease_expires_at < ?",
        )
        .bind(to_ts(now))
        .bind(to_ts(now))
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
                    script_release,
                    local_script_release,
                })
            })
            .collect()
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
                EXISTS (SELECT 1 FROM job_runs r WHERE r.agent_id = a.id AND r.status = 'running'),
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

fn push_run_filters(qb: &mut QueryBuilder<'_, Sqlite>, filter: &RunFilter) {
    if let Some(job_id) = filter.job_id {
        qb.push(" AND r.job_id = ").push_bind(job_id.to_string());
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

    Ok(Job {
        id: parse_uuid(&row.try_get::<String, _>("id").map_err(db_err)?)?,
        name: row.try_get("name").map_err(db_err)?,
        description: row.try_get("description").map_err(db_err)?,
        command: row.try_get("command").map_err(db_err)?,
        script_path: row.try_get("script_path").map_err(db_err)?,
        working_dir,
        agent_ids: serde_json::from_str(&agent_ids).map_err(CsError::internal)?,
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

fn row_to_run(row: &SqliteRow) -> CsResult<JobRun> {
    let agent_id: Option<String> = row.try_get("agent_id").map_err(db_err)?;
    let status: String = row.try_get("status").map_err(db_err)?;
    let trigger: String = row.try_get("trigger").map_err(db_err)?;
    let exit_code: Option<i64> = row.try_get("exit_code").map_err(db_err)?;

    Ok(JobRun {
        id: parse_uuid(&row.try_get::<String, _>("id").map_err(db_err)?)?,
        job_id: parse_uuid(&row.try_get::<String, _>("job_id").map_err(db_err)?)?,
        job_name: row.try_get("job_name").map_err(db_err)?,
        script_commit: row.try_get("script_commit").map_err(db_err)?,
        agent_id: agent_id.map(|raw| parse_uuid(&raw)).transpose()?,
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
