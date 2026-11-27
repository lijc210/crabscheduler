use std::collections::BTreeMap;

use chrono::Utc;
use cs_core::api::{AgentRegisterRequest, TaskResultRequest};
use cs_core::model::{
    Job, JobExecutionMode, JobNotification, JobRun, NotificationEvent, RunStatus, ScheduleKind,
    TriggerKind, Workflow, WorkflowRunStatus,
};
use cs_core::release::{sha256, GitVersion, ReleaseFile, ReleaseManifest};
use cs_server::store::{RunFilter, Store};
use uuid::Uuid;

fn temp_database() -> (String, tempfile::TempDir) {
    let dir = tempfile::tempdir().unwrap();
    (format!("sqlite://{}/test.db", dir.path().display()), dir)
}

fn sample_job() -> Job {
    let now = Utc::now();
    Job {
        execution: None,
        notification: None,
        id: Uuid::new_v4(),
        name: "test-job".to_owned(),
        description: String::new(),
        command: "echo hi".to_owned(),
        script_path: None,
        working_dir: None,
        agent_ids: Vec::new(),
        execution_mode: JobExecutionMode::FirstAvailable,
        schedule_kind: ScheduleKind::Manual,
        schedule_expr: String::new(),
        enabled: true,
        resident: false,
        resident_stopped: false,
        max_concurrency: 1,
        timeout_secs: 30,
        labels: BTreeMap::new(),
        created_at: now,
        updated_at: now,
    }
}

async fn create_run(store: &Store, job_id: Uuid) -> cs_core::CsResult<Option<JobRun>> {
    let runs = store.create_runs(job_id, TriggerKind::Manual).await?;
    assert!(runs.len() <= 1);
    match runs.first() {
        Some(&id) => store.get_run(id).await.map(Some),
        None => Ok(None),
    }
}

async fn register(store: &Store, name: &str) -> Uuid {
    store
        .register_agent(&AgentRegisterRequest {
            name: name.into(),
            hostname: "test".into(),
            os: "linux".into(),
            arch: "arm64".into(),
            version: "test".into(),
            labels: BTreeMap::new(),
            label: String::new(),
            capacity: 1,
        })
        .await
        .unwrap()
}

#[tokio::test]
async fn resident_job_reports_stop_signals_and_persists_clean_exit() {
    let (url, _dir) = temp_database();
    let store = Store::connect(&url).await.unwrap();
    let mut job = sample_job();
    job.resident = true;
    store.insert_job(&job).await.unwrap();
    let agent_id = register(&store, "resident-agent").await;

    let run_id = store
        .create_runs(job.id, TriggerKind::Schedule)
        .await
        .unwrap()[0];
    let assigned = store
        .lease_runs(agent_id, &BTreeMap::new(), 1, true, &[], false)
        .await
        .unwrap();
    assert_eq!(assigned[0].run_id, run_id);
    assert!(assigned[0].resident);

    job.enabled = false;
    job.updated_at = Utc::now();
    store.save_job(&job).await.unwrap();
    assert_eq!(
        store.cancelled_run_ids(agent_id, &[run_id]).await.unwrap(),
        vec![run_id]
    );
    store
        .finish_run(&TaskResultRequest {
            run_id,
            agent_id,
            status: RunStatus::Canceled,
            exit_code: None,
            output: None,
            stderr: None,
            error: Some("disabled".into()),
            duration_ms: Some(10),
        })
        .await
        .unwrap();

    job.enabled = true;
    job.resident_stopped = false;
    job.updated_at = Utc::now();
    store.save_job(&job).await.unwrap();
    let next_run = store
        .create_runs(job.id, TriggerKind::Schedule)
        .await
        .unwrap()[0];
    store
        .lease_runs(agent_id, &BTreeMap::new(), 1, true, &[], false)
        .await
        .unwrap();
    store
        .finish_run(&TaskResultRequest {
            run_id: next_run,
            agent_id,
            status: RunStatus::Succeeded,
            exit_code: Some(0),
            output: None,
            stderr: None,
            error: None,
            duration_ms: Some(10),
        })
        .await
        .unwrap();
    assert!(store.get_job(job.id).await.unwrap().resident_stopped);
}

#[tokio::test]
async fn workflow_steps_queue_sequentially_and_complete_as_one_run() {
    let (url, _dir) = temp_database();
    let store = Store::connect(&url).await.unwrap();
    let first = sample_job();
    let second = sample_job();
    store.insert_job(&first).await.unwrap();
    store.insert_job(&second).await.unwrap();

    let now = Utc::now();
    let workflow = Workflow {
        id: Uuid::new_v4(),
        name: "ordered workflow".into(),
        description: String::new(),
        schedule_kind: ScheduleKind::Manual,
        schedule_expr: String::new(),
        enabled: true,
        step_job_ids: vec![first.id, second.id],
        step_job_names: Vec::new(),
        created_at: now,
        updated_at: now,
    };
    store.save_workflow(&workflow).await.unwrap();
    assert_eq!(store.list_jobs(None, None).await.unwrap().len(), 0);

    let workflow_run_id = store
        .create_workflow_run(workflow.id, TriggerKind::Manual)
        .await
        .unwrap();
    store.advance_workflow_runs().await.unwrap();
    let run = store.get_workflow_run(workflow_run_id).await.unwrap();
    assert_eq!(run.status, WorkflowRunStatus::Queued);
    assert_eq!(run.steps[0].status, "queued");
    assert_eq!(run.steps[1].status, "waiting");

    let agent_id = register(&store, "workflow-agent").await;
    let assigned = store
        .lease_runs(agent_id, &BTreeMap::new(), 1, true, &[], false)
        .await
        .unwrap();
    assert_eq!(assigned.len(), 1);
    store
        .finish_run(&TaskResultRequest {
            run_id: assigned[0].run_id,
            agent_id,
            status: RunStatus::Succeeded,
            exit_code: Some(0),
            output: None,
            stderr: None,
            error: None,
            duration_ms: Some(5),
        })
        .await
        .unwrap();
    store.advance_workflow_runs().await.unwrap();

    let run = store.get_workflow_run(workflow_run_id).await.unwrap();
    assert_eq!(run.steps[0].status, "succeeded");
    assert_eq!(run.steps[1].status, "queued");
    let assigned = store
        .lease_runs(agent_id, &BTreeMap::new(), 1, true, &[], false)
        .await
        .unwrap();
    assert_eq!(assigned.len(), 1);
    assert_eq!(assigned[0].job_id, second.id);
    store
        .finish_run(&TaskResultRequest {
            run_id: assigned[0].run_id,
            agent_id,
            status: RunStatus::Succeeded,
            exit_code: Some(0),
            output: None,
            stderr: None,
            error: None,
            duration_ms: Some(5),
        })
        .await
        .unwrap();
    store.advance_workflow_runs().await.unwrap();
    assert_eq!(
        store
            .get_workflow_run(workflow_run_id)
            .await
            .unwrap()
            .status,
        WorkflowRunStatus::Succeeded
    );
}

#[tokio::test]
async fn failed_workflow_step_skips_downstream_steps() {
    let (url, _dir) = temp_database();
    let store = Store::connect(&url).await.unwrap();
    let first = sample_job();
    let second = sample_job();
    store.insert_job(&first).await.unwrap();
    store.insert_job(&second).await.unwrap();
    let now = Utc::now();
    let workflow = Workflow {
        id: Uuid::new_v4(),
        name: "failure workflow".into(),
        description: String::new(),
        schedule_kind: ScheduleKind::Manual,
        schedule_expr: String::new(),
        enabled: true,
        step_job_ids: vec![first.id, second.id],
        step_job_names: Vec::new(),
        created_at: now,
        updated_at: now,
    };
    store.save_workflow(&workflow).await.unwrap();
    let workflow_run_id = store
        .create_workflow_run(workflow.id, TriggerKind::Manual)
        .await
        .unwrap();
    store.advance_workflow_runs().await.unwrap();

    let agent_id = register(&store, "workflow-failure-agent").await;
    let assigned = store
        .lease_runs(agent_id, &BTreeMap::new(), 1, true, &[], false)
        .await
        .unwrap();
    store
        .finish_run(&TaskResultRequest {
            run_id: assigned[0].run_id,
            agent_id,
            status: RunStatus::Failed,
            exit_code: Some(1),
            output: None,
            stderr: None,
            error: Some("step failed".into()),
            duration_ms: Some(5),
        })
        .await
        .unwrap();
    store.advance_workflow_runs().await.unwrap();

    let run = store.get_workflow_run(workflow_run_id).await.unwrap();
    assert_eq!(run.status, WorkflowRunStatus::Failed);
    assert_eq!(run.steps[0].status, "failed");
    assert_eq!(run.steps[1].status, "skipped");
    assert!(store
        .list_runs(&RunFilter {
            job_id: None,
            agent_id: None,
            status: None,
            limit: 50,
            offset: 0,
        })
        .await
        .unwrap()
        .items
        .is_empty());
}

#[tokio::test]
async fn webhook_events_follow_committed_run_transitions_and_survive_restart() {
    let (url, _dir) = temp_database();
    let store = Store::connect(&url).await.unwrap();
    let mut job = sample_job();
    let hook = Uuid::new_v4();
    job.max_concurrency = 5;
    job.notification = Some(JobNotification {
        webhook_id: hook,
        events: vec![
            NotificationEvent::Started,
            NotificationEvent::Succeeded,
            NotificationEvent::Failed,
        ],
    });
    store.insert_job(&job).await.unwrap();
    let pool = sqlx::SqlitePool::connect(&url).await.unwrap();
    create_run(&store, job.id).await.unwrap().unwrap();
    let queued_events: i64 = sqlx::query_scalar("SELECT count(*) FROM webhook_outbox")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(queued_events, 0);
    for _ in 0..4 {
        create_run(&store, job.id).await.unwrap().unwrap();
    }
    let agent_id = register(&store, "notifier").await;
    let tasks = store
        .lease_runs(agent_id, &BTreeMap::new(), 5, false, &[], false)
        .await
        .unwrap();
    assert_eq!(tasks.len(), 5);
    for (task, status) in tasks.iter().zip([
        RunStatus::Succeeded,
        RunStatus::Failed,
        RunStatus::Timeout,
        RunStatus::Canceled,
    ]) {
        let result = TaskResultRequest {
            run_id: task.run_id,
            agent_id,
            status,
            exit_code: None,
            output: Some("not sent".into()),
            stderr: None,
            error: None,
            duration_ms: None,
        };
        store.finish_run_once(&result).await.unwrap();
        store.finish_run_once(&result).await.unwrap();
    }
    assert_eq!(
        store
            .expire_leases(Utc::now() + chrono::Duration::minutes(5), 60)
            .await
            .unwrap(),
        1
    );
    // An event excluded by the subscription is not queued.
    job.notification.as_mut().unwrap().events = vec![NotificationEvent::Succeeded];
    store.save_job(&job).await.unwrap();
    create_run(&store, job.id).await.unwrap().unwrap();
    assert_eq!(
        store
            .lease_runs(agent_id, &BTreeMap::new(), 1, false, &[], false)
            .await
            .unwrap()
            .len(),
        1
    );
    drop(store);
    drop(pool);
    let pool = sqlx::SqlitePool::connect(&url).await.unwrap();
    let entries: Vec<(String, String)> =
        sqlx::query_as("SELECT webhook_id, payload FROM webhook_outbox ORDER BY id")
            .fetch_all(&pool)
            .await
            .unwrap();
    assert_eq!(entries.len(), 9);
    for ((id, raw), (event, status)) in
        entries
            .into_iter()
            .zip([("started", "running"); 5].into_iter().chain([
                ("succeeded", "succeeded"),
                ("failed", "failed"),
                ("failed", "timeout"),
                ("failed", "failed"),
            ]))
    {
        assert_eq!(id, hook.to_string());
        let partial: serde_json::Value = serde_json::from_str(&raw).unwrap();
        assert_eq!(partial["jobId"], job.id.to_string());
        assert_eq!(partial["agentId"], agent_id.to_string());
        assert_eq!(partial["event"], event);
        assert_eq!(partial["status"], status);
        assert!(!raw.contains("not sent"));
    }
}

#[tokio::test]
async fn managed_runs_pin_the_published_commit_and_require_ready_agents() {
    let unscoped = Store::connect("sqlite::memory:").await.unwrap();
    let store = unscoped.clone().with_script_scope("test-scripts".into());
    let mut job = sample_job();
    job.command.clear();
    job.script_path = Some("bin/run.sh".to_owned());
    job.max_concurrency = 3;
    store.insert_job(&job).await.unwrap();
    assert!(create_run(&store, job.id).await.is_err());

    let mut package = ReleaseManifest {
        version: GitVersion {
            id: "a".repeat(40),
            summary: "first".to_owned(),
            author: "test".to_owned(),
            committed_at: Utc::now(),
        },
        files: vec![ReleaseFile {
            path: "bin/run.sh".to_owned(),
            sha256: sha256(b""),
            size: 0,
            executable: true,
        }],
    };
    // Legacy records have no scope and remain downloadable, but are not active anywhere.
    let legacy = unscoped.publish(&package).await.unwrap().commit;
    assert!(store.release(&legacy).await.unwrap().is_some());
    assert!(store.active_release().await.unwrap().is_none());
    assert!(store.publications().await.unwrap().is_empty());
    assert!(create_run(&store, job.id).await.is_err());

    let first = store.publish(&package).await.unwrap().commit;
    let first_run = create_run(&store, job.id).await.unwrap().unwrap();
    package.version.id = "b".repeat(40);
    let second = store.publish(&package).await.unwrap().commit;
    let second_run = create_run(&store, job.id).await.unwrap().unwrap();
    assert_eq!(first_run.script_commit.as_deref(), Some(first.as_str()));
    assert_eq!(second_run.script_commit.as_deref(), Some(second.as_str()));

    let labels = BTreeMap::new();
    let agent = store
        .register_agent(&AgentRegisterRequest {
            name: "release-agent".to_owned(),
            hostname: "host".to_owned(),
            os: "test".to_owned(),
            arch: "test".to_owned(),
            version: "0".to_owned(),
            labels: labels.clone(),
            label: String::new(),
            capacity: 2,
        })
        .await
        .unwrap();
    assert!(store
        .lease_runs(agent, &labels, 2, false, &[], false)
        .await
        .unwrap()
        .is_empty());
    assert_eq!(
        store.pending_release(agent, &labels, &[]).await.unwrap(),
        Some(first.clone())
    );
    let assigned = store
        .lease_runs(
            agent,
            &labels,
            2,
            false,
            std::slice::from_ref(&second),
            false,
        )
        .await
        .unwrap();
    assert_eq!(assigned.len(), 1);
    assert_eq!(assigned[0].run_id, second_run.id);
    assert_eq!(
        assigned[0].released_script.as_ref().unwrap().path,
        "bin/run.sh"
    );
    let old = store.release(&first).await.unwrap().unwrap();
    store.publish(&old).await.unwrap();
    let republished = create_run(&store, job.id).await.unwrap().unwrap();
    assert_eq!(republished.script_commit, Some(first));
    assert_eq!(store.publications().await.unwrap().len(), 3);

    package.version.id = "c".repeat(40);
    let unreferenced = store.publish(&package).await.unwrap().commit;
    package.version.id = "d".repeat(40);
    let current = store.publish(&package).await.unwrap().commit;
    assert!(store.publish(&package).await.is_err());
    store.prune_releases(1).await.unwrap();
    assert!(store
        .publications()
        .await
        .unwrap()
        .iter()
        .all(|p| p.commit == current));
    assert_eq!(store.current_release_id().await.unwrap(), Some(current));
    assert!(store.release(&second).await.unwrap().is_some());
    assert!(store.release(&unreferenced).await.unwrap().is_none());
}

#[tokio::test]
async fn run_retention_uses_completion_time_and_retries_log_removal_after_restart() {
    let (url, temp) = temp_database();
    let store = Store::connect(&url).await.unwrap();
    let mut job = sample_job();
    job.max_concurrency = 4;
    store.insert_job(&job).await.unwrap();
    let agent_id = register(&store, "retention").await;
    let mut runs = Vec::new();
    for _ in 0..4 {
        runs.push(create_run(&store, job.id).await.unwrap().unwrap().id);
    }
    let tasks = store
        .lease_runs(agent_id, &BTreeMap::new(), 3, false, &[], false)
        .await
        .unwrap();
    let expired = tasks[0].run_id;
    let recent = tasks[1].run_id;
    for run_id in [expired, recent] {
        store
            .finish_run(&TaskResultRequest {
                run_id,
                agent_id,
                status: RunStatus::Succeeded,
                exit_code: Some(0),
                output: Some("test log".into()),
                stderr: None,
                error: None,
                duration_ms: Some(5),
            })
            .await
            .unwrap();
    }
    let pool = sqlx::SqlitePool::connect(&url).await.unwrap();
    let cutoff = Utc::now() - chrono::Duration::days(30);
    let old = (cutoff - chrono::Duration::seconds(1))
        .to_rfc3339_opts(chrono::SecondsFormat::Millis, true);
    sqlx::query("UPDATE job_runs SET queued_at = ?")
        .bind(&old)
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query("UPDATE job_runs SET finished_at = ? WHERE id = ?")
        .bind(&old)
        .bind(expired.to_string())
        .execute(&pool)
        .await
        .unwrap();

    store.prune_runs(cutoff).await.unwrap();
    assert!(store.get_run(expired).await.is_err());
    let dir = temp
        .path()
        .join("test.db.run-logs")
        .join(job.id.to_string());
    assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 2);
    drop(store);

    let store = Store::connect(&url).await.unwrap();
    store.clean_expired_logs().await.unwrap();
    store.clean_expired_logs().await.unwrap();
    assert_eq!(std::fs::read_dir(dir).unwrap().count(), 1);
    assert_eq!(
        store.get_run(recent).await.unwrap().output.as_deref(),
        Some("test log")
    );
    assert_eq!(
        store.get_run(tasks[2].run_id).await.unwrap().status,
        RunStatus::Running
    );
    let queued = runs
        .into_iter()
        .find(|id| tasks.iter().all(|task| task.run_id != *id))
        .unwrap();
    assert_eq!(
        store.get_run(queued).await.unwrap().status,
        RunStatus::Queued
    );
}

#[tokio::test]
async fn job_run_lifecycle() {
    let (url, temp) = temp_database();
    let store = Store::connect(&url).await.expect("store connects");
    let job = sample_job();
    store.insert_job(&job).await.expect("job inserted");

    let run = create_run(&store, job.id)
        .await
        .expect("run is queued")
        .expect("run is created");
    assert_eq!(run.status, RunStatus::Queued);

    // The concurrency budget is 1, so a second trigger is rejected.
    assert!(create_run(&store, job.id)
        .await
        .expect("query succeeds")
        .is_none());

    let agent_id = store
        .register_agent(&AgentRegisterRequest {
            name: "agent".to_owned(),
            hostname: "host".to_owned(),
            os: "test".to_owned(),
            arch: "test".to_owned(),
            version: "0".to_owned(),
            labels: BTreeMap::new(),
            label: String::new(),
            capacity: 1,
        })
        .await
        .expect("agent registered");

    let tasks = store
        .lease_runs(agent_id, &BTreeMap::new(), 4, false, &[], false)
        .await
        .expect("lease succeeds");
    assert_eq!(tasks.len(), 1);
    assert_eq!(tasks[0].run_id, run.id);

    let leased = store.get_run(run.id).await.expect("run exists");
    assert_eq!(leased.status, RunStatus::Running);

    // While the run is leased, a second poll must not hand it out again.
    assert!(store
        .lease_runs(agent_id, &BTreeMap::new(), 4, false, &[], false)
        .await
        .expect("poll succeeds")
        .is_empty());

    let mut result = TaskResultRequest {
        run_id: run.id,
        agent_id: Uuid::new_v4(),
        status: RunStatus::Succeeded,
        exit_code: Some(0),
        output: Some("hi\n[stderr]\n日志".to_owned()),
        stderr: None,
        error: Some("execution diagnostic".to_owned()),
        duration_ms: Some(5),
    };
    let log_dir = temp
        .path()
        .join("test.db.run-logs")
        .join(job.id.to_string());
    assert!(store.finish_run_once(&result).await.is_err());
    assert!(!log_dir.exists(), "another agent cannot create a log");

    result.agent_id = agent_id;
    std::fs::write(&log_dir, "blocked").unwrap();
    assert!(store.finish_run_once(&result).await.is_err());
    assert_eq!(
        store.get_run(run.id).await.unwrap().status,
        RunStatus::Running
    );
    std::fs::remove_file(&log_dir).unwrap();

    store.finish_run_once(&result).await.expect("result stored");
    store
        .finish_run_once(&result)
        .await
        .expect("retry accepted");
    let pool = sqlx::SqlitePool::connect(&url).await.unwrap();
    let (db_output, db_error, hash): (Option<String>, Option<String>, String) =
        sqlx::query_as("SELECT output, error, log_hash FROM job_runs WHERE id = ?")
            .bind(run.id.to_string())
            .fetch_one(&pool)
            .await
            .unwrap();
    assert!(db_output.is_none() && db_error.is_none());
    let log_file = log_dir.join(format!("{}-{hash}.json", run.id));
    let file = std::fs::read(&log_file).unwrap();
    assert_eq!(sha256(&file), hash);
    let log: serde_json::Value = serde_json::from_slice(&file).unwrap();
    assert_eq!(
        log,
        serde_json::json!({"output": result.output, "error": result.error})
    );
    result.output = Some("changed".into());
    assert!(store.finish_run_once(&result).await.is_err());
    assert_eq!(std::fs::read_dir(&log_dir).unwrap().count(), 1);
    pool.close().await;
    drop(store);

    let store = Store::connect(&url).await.expect("store reopens");

    let finished = store.get_run(run.id).await.expect("run exists");
    assert_eq!(finished.status, RunStatus::Succeeded);
    assert_eq!(finished.output.as_deref(), Some("hi\n[stderr]\n日志"));
    assert_eq!(finished.error.as_deref(), Some("execution diagnostic"));

    let page = store
        .list_runs(&RunFilter {
            agent_id: None,
            job_id: Some(job.id),
            status: None,
            limit: 10,
            offset: 0,
        })
        .await
        .expect("runs listed");
    assert_eq!(page.total, 1);
    assert!(page.items[0].output.is_none() && page.items[0].error.is_none());

    store.delete_job(job.id).await.expect("job deleted");
    assert!(!log_dir.exists(), "job removal cleans up its files");
    assert!(
        store.get_run(run.id).await.is_err(),
        "runs are removed together with the job"
    );

    drop(store);
}

#[tokio::test]
async fn legacy_run_logs_migrate_only_after_durable_write() {
    use sqlx::{migrate::Migrator, sqlite::SqliteConnectOptions, SqlitePool};

    let (url, temp) = temp_database();
    let options = url
        .parse::<SqliteConnectOptions>()
        .unwrap()
        .create_if_missing(true);
    let pool = SqlitePool::connect_with(options).await.unwrap();
    let migrator = Migrator {
        migrations: sqlx::migrate!("./migrations")
            .iter()
            .filter(|migration| migration.version < 11)
            .cloned()
            .collect::<Vec<_>>()
            .into(),
        ..Migrator::DEFAULT
    };
    migrator.run(&pool).await.unwrap();
    let (job, run) = (Uuid::new_v4(), Uuid::new_v4());
    let timestamp = Utc::now().to_rfc3339();
    sqlx::query("INSERT INTO jobs (id, name, command, schedule_kind, created_at, updated_at) VALUES (?, 'old', 'echo old', 'manual', ?, ?)")
        .bind(job.to_string()).bind(&timestamp).bind(&timestamp).execute(&pool).await.unwrap();
    sqlx::query("INSERT INTO job_runs (id, job_id, status, trigger, output, error, queued_at) VALUES (?, ?, 'failed', 'manual', 'legacy stdout', 'legacy error', ?)")
        .bind(run.to_string()).bind(job.to_string()).bind(&timestamp).execute(&pool).await.unwrap();

    let root = temp.path().join("test.db.run-logs");
    std::fs::create_dir(&root).unwrap();
    let log_dir = root.join(job.to_string());
    std::fs::write(&log_dir, "blocked").unwrap();
    assert!(Store::connect(&url).await.is_err());
    let legacy: (String, String, Option<String>) =
        sqlx::query_as("SELECT output, error, log_hash FROM job_runs")
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(
        legacy,
        ("legacy stdout".into(), "legacy error".into(), None)
    );
    std::fs::remove_file(&log_dir).unwrap();

    for _ in 0..2 {
        let store = Store::connect(&url).await.unwrap();
        let retention = store.runtime_settings().await.unwrap().retention;
        assert_eq!(retention.run_retention_days, 0);
        assert_eq!(retention.script_release_retention_count, 0);
        assert_eq!(retention.agent_release_retention_count, 0);
        let saved = store.get_run(run).await.unwrap();
        assert_eq!(saved.output.as_deref(), Some("legacy stdout"));
        assert_eq!(saved.error.as_deref(), Some("legacy error"));
        assert_eq!(std::fs::read_dir(&log_dir).unwrap().count(), 1);
    }
    let remaining: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM job_runs WHERE output IS NOT NULL OR error IS NOT NULL",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(remaining, 0);
    pool.close().await;
}

#[tokio::test]
async fn job_is_leased_to_either_selected_agent_but_not_others() {
    let (url, _temp) = temp_database();
    let store = Store::connect(&url).await.expect("store connects");

    let first = register(&store, "first").await;
    let second = register(&store, "second").await;
    let other = register(&store, "other").await;
    let mut job = sample_job();
    job.agent_ids = vec![first, second];
    job.max_concurrency = 2;
    job.labels.insert("env".to_owned(), "dev".to_owned());
    store.insert_job(&job).await.expect("job inserted");
    assert_eq!(
        store.get_job(job.id).await.unwrap().agent_ids,
        job.agent_ids
    );
    for _ in 0..2 {
        create_run(&store, job.id).await.unwrap().unwrap();
    }

    let tasks = store
        .lease_runs(other, &job.labels, 1, false, &[], false)
        .await
        .unwrap();
    assert!(tasks.is_empty(), "unselected agents must not claim the job");
    assert!(
        store
            .lease_runs(first, &BTreeMap::new(), 1, false, &[], false)
            .await
            .unwrap()
            .is_empty(),
        "legacy label filters still apply"
    );

    let first_tasks = store
        .lease_runs(first, &job.labels, 1, false, &[], false)
        .await
        .unwrap();
    let second_tasks = store
        .lease_runs(second, &job.labels, 1, false, &[], false)
        .await
        .unwrap();
    assert_eq!(first_tasks.len(), 1);
    assert_eq!(second_tasks.len(), 1);
    assert_eq!(first_tasks[0].job_id, job.id);
    assert_eq!(second_tasks[0].job_id, job.id);
    assert_ne!(first_tasks[0].run_id, second_tasks[0].run_id);

    job.agent_ids.clear();
    store.save_job(&job).await.unwrap();
    assert!(store.get_job(job.id).await.unwrap().agent_ids.is_empty());

    drop(store);
}

#[tokio::test]
async fn ineligible_runs_do_not_block_later_eligible_runs() {
    let (url, _temp) = temp_database();
    let store = Store::connect(&url).await.unwrap();
    let agent = register(&store, "agent").await;

    let mut pinned = sample_job();
    pinned.agent_ids = vec![Uuid::new_v4()];
    pinned.max_concurrency = 9;
    store.insert_job(&pinned).await.unwrap();
    for _ in 0..9 {
        create_run(&store, pinned.id).await.unwrap().unwrap();
    }

    let eligible = sample_job();
    store.insert_job(&eligible).await.unwrap();
    let run = create_run(&store, eligible.id).await.unwrap().unwrap();
    let tasks = store
        .lease_runs(agent, &BTreeMap::new(), 1, false, &[], false)
        .await
        .unwrap();
    assert_eq!(tasks.len(), 1);
    assert_eq!(tasks[0].run_id, run.id);

    drop(store);
}
